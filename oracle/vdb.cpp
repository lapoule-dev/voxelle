// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev
//
// Oracle for voxelle-vdb: writes small .vdb files with the reference
// library (every grid type, every compression, half floats, tiles at every
// level, the inactive-value cases of mask compression, every map, every
// metadata type, instances, a stream), then reads them back with the same
// library and prints what it read: header, metadata bytes, map parameters,
// and digests of each tree (its exact node structure, and the voxels of a
// region after a clipped read). Test-only: built and run by
// docker/Dockerfile.oracle, never shipped.
//
// Digest: 64-bit FNV-1a over a canonical byte stream (see voxelle-vdb's
// tests/oracle.rs, which computes the same stream).

#include <openvdb/openvdb.h>
#include <openvdb/io/Stream.h>
#include <openvdb/tools/LevelSetSphere.h>

#include <cinttypes>
#include <cstdio>
#include <cstring>
#include <fstream>
#include <functional>
#include <map>
#include <string>
#include <vector>

using namespace openvdb;

static std::string OUT = "/out/vdb/";

// ---- canonical bytes and the digest ---------------------------------------

struct Fnv {
    uint64_t h = 0xcbf29ce484222325ull;
    void bytes(const void* p, size_t n) {
        const uint8_t* b = static_cast<const uint8_t*>(p);
        for (size_t i = 0; i < n; ++i) { h ^= b[i]; h *= 0x100000001b3ull; }
    }
    void u8(uint8_t v) { bytes(&v, 1); }
    void u32(uint32_t v) { bytes(&v, 4); }
    void i32(int32_t v) { bytes(&v, 4); }
    void coord(const Coord& c) { i32(c.x()); i32(c.y()); i32(c.z()); }
};

template<typename T> struct Bytes { static void put(Fnv& f, const T& v) { f.bytes(&v, sizeof(T)); } };
template<> struct Bytes<bool> { static void put(Fnv& f, const bool& v) { f.u8(v ? 1 : 0); } };
static_assert(sizeof(math::half) == 2, "a half is its 16 bits");
template<typename T> struct Bytes<math::Vec3<T>> {
    static void put(Fnv& f, const math::Vec3<T>& v) { for (int i = 0; i < 3; ++i) Bytes<T>::put(f, v[i]); }
};

static void hexbytes(const void* p, size_t n) {
    const uint8_t* b = static_cast<const uint8_t*>(p);
    for (size_t i = 0; i < n; ++i) std::printf("%02x", b[i]);
    if (n == 0) std::printf("-");
}
static void hexstr(const std::string& s) { hexbytes(s.data(), s.size()); }
static void hexd(double d) { uint64_t u; std::memcpy(&u, &d, 8); std::printf(" %016" PRIx64, u); }
static void hexv(const Vec3d& v) { hexd(v.x()); hexd(v.y()); hexd(v.z()); }
static void hexm(const Mat4d& m) { for (int r = 0; r < 4; ++r) for (int c = 0; c < 4; ++c) hexd(m(r, c)); }

// The structure stream: the background, then the root entries by origin
// ('R' tile: origin, value, state; 'U' upper node: origin, then its 32768
// slots: 'T' tile slot value state, or 'L' slot and the lower node: its
// 4096 slots, 't' slot value state, or 'F' slot, the leaf's 8 mask words
// and its 512 values). A mask grid's values are its states: none written.
template<typename GridT, bool IsMask>
static uint64_t structure(const GridT& g) {
    using TreeT = typename GridT::TreeType;
    using ValueT = typename TreeT::ValueType;
    using RootT = typename TreeT::RootNodeType;
    using UpperT = typename RootT::ChildNodeType;
    using LowerT = typename UpperT::ChildNodeType;
    using LeafT = typename LowerT::ChildNodeType;
    Fnv f;
    auto val = [&](const ValueT& v) { if (!IsMask) Bytes<ValueT>::put(f, v); };
    const RootT& root = g.tree().root();
    f.u8('B'); val(root.background());
    std::map<Coord, int> order; // 0 tile, 1 child
    for (auto it = root.cbeginValueAll(); it; ++it) order[it.getCoord()] = 0;
    for (auto it = root.cbeginChildOn(); it; ++it) order[it.getCoord()] = 1;
    for (auto& [c, kind] : order) {
        if (kind == 0) {
            ValueT v; bool on = root.probeValue(c, v);
            f.u8('R'); f.coord(c); val(v); f.u8(on);
            continue;
        }
        const UpperT* u = root.template probeConstNode<UpperT>(c);
        f.u8('U'); f.coord(u->origin());
        for (Index i = 0; i < UpperT::NUM_VALUES; ++i) {
            if (!u->isChildMaskOn(i)) {
                f.u8('T'); f.u32(i); val(u->getValueUnsafe(i)); f.u8(u->isValueMaskOn(i));
                continue;
            }
            const LowerT* l = u->probeConstChild(u->offsetToGlobalCoord(i));
            f.u8('L'); f.u32(i);
            for (Index j = 0; j < LowerT::NUM_VALUES; ++j) {
                if (!l->isChildMaskOn(j)) {
                    f.u8('t'); f.u32(j); val(l->getValueUnsafe(j)); f.u8(l->isValueMaskOn(j));
                    continue;
                }
                const LeafT* leaf = l->probeConstChild(l->offsetToGlobalCoord(j));
                f.u8('F'); f.u32(j);
                for (Index w = 0; w < 8; ++w) {
                    uint64_t word = leaf->getValueMask().template getWord<Index64>(w);
                    f.bytes(&word, 8);
                }
                for (Index n = 0; n < LeafT::SIZE; ++n) val(leaf->getValue(n));
            }
        }
    }
    return f.h;
}

// The voxels of `region`, x then y then z: each value and state.
template<typename GridT, bool IsMask>
static uint64_t region(const GridT& g, const CoordBBox& r) {
    Fnv f;
    auto acc = g.getConstAccessor();
    for (int x = r.min().x(); x <= r.max().x(); ++x)
        for (int y = r.min().y(); y <= r.max().y(); ++y)
            for (int z = r.min().z(); z <= r.max().z(); ++z) {
                Coord c(x, y, z);
                if (!IsMask) Bytes<typename GridT::ValueType>::put(f, acc.getValue(c));
                f.u8(acc.isValueOn(c));
            }
    return f.h;
}

// ---- dumps ----------------------------------------------------------------

static void meta(const char* tag, int i, const MetaMap& m) {
    for (auto it = m.beginMeta(); it != m.endMeta(); ++it) {
        std::ostringstream os;
        it->second->write(os); // u32 size, then the value bytes
        std::string s = os.str().substr(4);
        std::printf("%s %d ", tag, i); hexstr(it->first); std::printf(" "); hexstr(it->second->typeName());
        std::printf(" "); hexstr(s); std::printf("\n");
    }
}

static void xform(int i, const math::Transform& t) {
    math::MapBase::ConstPtr m = t.baseMap();
    std::printf("xform %d %s", i, m->type().c_str());
    if (auto p = t.constMap<math::TranslationMap>()) hexv(p->getTranslation());
    else if (auto p = t.constMap<math::UniformScaleMap>()) hexd(p->getScale().x());
    else if (auto p = t.constMap<math::ScaleMap>()) hexv(p->getScale());
    else if (auto p = t.constMap<math::UniformScaleTranslateMap>()) { hexd(p->getScale().x()); hexv(p->getTranslation()); }
    else if (auto p = t.constMap<math::ScaleTranslateMap>()) { hexv(p->getScale()); hexv(p->getTranslation()); }
    else if (auto p = t.constMap<math::NonlinearFrustumMap>()) {
        hexv(p->getBBox().min()); hexv(p->getBBox().max()); hexd(p->getTaper()); hexd(p->getDepth());
        hexm(p->secondMap().getMat4());
    } else hexm(m->getAffineMap()->getMat4());
    std::printf("\n");
}

template<typename GridT, bool IsMask>
static void dump_tree(int i, const GridT& g) {
    std::printf("tree %d struct %016" PRIx64 " active %" PRIu64 " leaves %" PRIu64 "\n", i,
        structure<GridT, IsMask>(g), g.tree().activeVoxelCount(), g.tree().leafCount());
}

template<typename F>
static bool dispatch(const GridBase& b, F&& f) {
#define VX(T, M) if (auto g = dynamic_cast<const T*>(&b)) { f.template operator()<T, M>(*g); return true; }
    VX(FloatGrid, false) VX(DoubleGrid, false) VX(HalfGrid, false) VX(Int32Grid, false)
    VX(Int64Grid, false) VX(Vec3SGrid, false) VX(Vec3DGrid, false) VX(Vec3IGrid, false)
    VX(BoolGrid, false) VX(MaskGrid, true)
#undef VX
    return false;
}

struct Clip { std::string grid; CoordBBox box; };

// The header flag is protected in the reference API.
struct File : io::File {
    using io::File::File;
    bool offsets() const { return inputHasGridOffsets(); }
};

static void dump(const std::string& name, const std::vector<Clip>& clips) {
    File file(OUT + name);
    file.open();
    std::printf("file %s version %u lib %u %u offsets %d uuid %s\n", name.c_str(), file.fileVersion(),
        file.libraryVersion().first, file.libraryVersion().second, file.offsets() ? 1 : 0,
        file.getUniqueTag().c_str());
    meta("fmeta", -1, *file.getMetadata());
    // Grids by unique name ("name" or "name[n]"), each read on its own (an
    // instance reads its parent's tree). The indices below are this order.
    std::vector<std::string> names;
    for (auto it = file.beginName(); it != file.endName(); ++it) names.push_back(it.gridName());
    int i = 0;
    for (const std::string& n : names) {
        GridBase::Ptr g = file.readGrid(n);
        std::printf("grid %d ", i); hexstr(n); std::printf(" %s\n", g->type().c_str());
        meta("gmeta", i, *g);
        xform(i, g->constTransform());
        dispatch(*g, [&]<typename T, bool M>(const T& t) { dump_tree<T, M>(i, t); });
        ++i;
    }
    for (const Clip& c : clips) {
        // A world box whose node-centred index box is `c.box` (identity maps).
        BBoxd world(c.box.min().asVec3d(), c.box.max().asVec3d() + Vec3d(0.5));
        GridBase::Ptr g = file.readGrid(c.grid, world);
        CoordBBox ib = g->constTransform().worldToIndexNodeCentered(world);
        CoordBBox r(ib.min() - Coord(3), ib.max() + Coord(3));
        dispatch(*g, [&]<typename T, bool M>(const T& t) {
            std::printf("clip %s ", name.c_str()); hexstr(c.grid);
            std::printf(" %d %d %d %d %d %d region %d %d %d %d %d %d hash %016" PRIx64 " active %" PRIu64 "\n",
                ib.min().x(), ib.min().y(), ib.min().z(), ib.max().x(), ib.max().y(), ib.max().z(),
                r.min().x(), r.min().y(), r.min().z(), r.max().x(), r.max().y(), r.max().z(),
                region<T, M>(t, r), t.tree().activeVoxelCount());
        });
    }
    file.close();
}

// ---- fixtures -------------------------------------------------------------

static uint64_t rs = 0x2545f4914f6cdd1dull;
static uint32_t rnd() { rs ^= rs << 13; rs ^= rs >> 7; rs ^= rs << 17; return uint32_t(rs >> 16); }

template<typename T> T val(int i);
template<> float val<float>(int i) { return 0.25f * float(i) - 7.0f; }
template<> double val<double>(int i) { return 1.0 / double(i + 3); }
template<> math::half val<math::half>(int i) { return math::half(0.5f * float(i) - 3.0f); }
template<> int32_t val<int32_t>(int i) { return i * 37 - 1000; }
template<> int64_t val<int64_t>(int i) { return (int64_t(i) << 33) | i; }
template<> Vec3s val<Vec3s>(int i) { return Vec3s(float(i), -0.5f * float(i), 1.0f / float(i + 1)); }
template<> Vec3d val<Vec3d>(int i) { return Vec3d(double(i) / 3.0, -double(i), 1e10 + i); }
template<> Vec3i val<Vec3i>(int i) { return Vec3i(i, -i, 2 * i); }
template<> bool val<bool>(int i) { return i % 3 != 0; }

// Voxels in two upper nodes (or one), inactive non-background voxels, and
// tiles at each level: a lower-node tile (8³), an upper-node tile (128³),
// a root tile (4096³).
template<typename GridT>
static typename GridT::Ptr make(const std::string& name, bool one_upper) {
    using V = typename GridT::ValueType;
    rs = 0x2545f4914f6cdd1dull;
    auto g = GridT::create(val<V>(-1));
    g->setName(name);
    auto acc = g->getAccessor();
    auto coord = [&]() {
        const int span = 48;
        int x = int(rnd() % span), y = int(rnd() % span), z = int(rnd() % span);
        if (!one_upper && rnd() % 2) x -= 4096 + 150;
        return Coord(x, y, z);
    };
    for (int i = 0; i < 60; ++i) acc.setValue(coord(), val<V>(i));
    for (int i = 0; i < 12; ++i) acc.setValueOff(coord(), val<V>(1000 + i));
    g->tree().addTile(1, Coord(64, 64, 64), val<V>(2000), true);
    g->tree().addTile(1, Coord(72, 64, 64), val<V>(2001), false);
    g->tree().addTile(2, Coord(256, 0, 0), val<V>(2002), true);
    g->tree().addTile(2, Coord(384, 0, 0), val<V>(2003), false);
    if (!one_upper) {
        g->tree().addTile(3, Coord(8192, 0, 0), val<V>(2004), true);
        g->tree().addTile(3, Coord(-8192, 0, 0), val<V>(2005), false);
    }
    return g;
}

static MaskGrid::Ptr make_mask(const std::string& name, bool one_upper) {
    rs = 0x2545f4914f6cdd1dull;
    auto g = MaskGrid::create();
    g->setName(name);
    auto acc = g->getAccessor();
    for (int i = 0; i < 60; ++i) {
        int x = int(rnd() % 48), y = int(rnd() % 48), z = int(rnd() % 48);
        if (!one_upper && rnd() % 2) x -= 4096 + 150;
        acc.setValueOn(Coord(x, y, z));
    }
    g->tree().addTile(1, Coord(64, 64, 64), true, true);
    g->tree().addTile(2, Coord(256, 0, 0), true, true);
    if (!one_upper) g->tree().addTile(3, Coord(8192, 0, 0), true, true);
    return g;
}

static void write(const std::string& name, const GridPtrVec& grids, uint32_t compression, const MetaMap& m = MetaMap()) {
    io::File f(OUT + name);
    f.setCompression(compression);
    f.write(grids, m);
    f.close();
}

static GridPtrVec all_types(bool heavy) {
    GridPtrVec v;
    v.push_back(make<FloatGrid>("float", !heavy));
    v.push_back(make<BoolGrid>("bool", !heavy));
    v.push_back(make_mask("mask", !heavy));
    if (heavy) {
        v.push_back(make<Int32Grid>("int32", false));
        v.push_back(make<DoubleGrid>("double", false));
        v.push_back(make<HalfGrid>("half", false));
        v.push_back(make<Int64Grid>("int64", false));
        v.push_back(make<Vec3SGrid>("vec3s", false));
        v.push_back(make<Vec3DGrid>("vec3d", false));
        v.push_back(make<Vec3IGrid>("vec3i", false));
    }
    return v;
}

// Leaves whose inactive values take each of the mask-compression cases.
static FloatGrid::Ptr inactive_cases() {
    const float bg = 3.0f;
    auto g = FloatGrid::create(bg);
    g->setName("cases");
    g->setGridClass(GRID_LEVEL_SET);
    auto acc = g->getAccessor();
    std::vector<std::vector<float>> cases = {
        {bg}, {-bg}, {7.5f}, {-bg, bg}, {bg, 7.5f}, {7.5f, -2.25f}, {7.5f, -2.25f, 1.0f}, {}};
    for (size_t k = 0; k < cases.size(); ++k) {
        Coord o(int(k) * 8, 0, 0);
        for (int n = 0; n < 512; ++n) {
            Coord c = o + Coord(n >> 6, (n >> 3) & 7, n & 7);
            const auto& in = cases[k];
            if (k + 1 == cases.size()) { acc.setValueOff(c, 7.5f); continue; } // no active voxel
            if (n % 5 == 0) acc.setValue(c, 0.1f * float(n));
            else acc.setValueOff(c, in[size_t(n) % in.size()]);
        }
    }
    return g;
}

static FloatGrid::Ptr sphere() {
    auto g = tools::createLevelSetSphere<FloatGrid>(10.0f, Vec3f(3.0f, 4.0f, 5.0f), 1.0f, 3.0f);
    g->setName("sphere");
    return g;
}

static void maps_file() {
    using namespace math;
    GridPtrVec v;
    auto add = [&](const std::string& n, MapBase::Ptr m) {
        auto g = FloatGrid::create(0.0f);
        g->setName(n);
        g->setTransform(Transform::Ptr(new Transform(m)));
        g->tree().setValue(Coord(1, 2, 3), 4.5f);
        v.push_back(g);
    };
    Mat4d a(0.9, 0.1, -0.2, 0.0, -0.3, 1.1, 0.05, 0.0, 0.2, -0.15, 0.7, 0.0, 12.5, -3.25, 1000.125, 1.0);
    add("translation", MapBase::Ptr(new TranslationMap(Vec3d(1.5, -2.25, 100000.1))));
    add("scale", MapBase::Ptr(new ScaleMap(Vec3d(0.1, 0.3, 7.0))));
    add("uniform_scale", MapBase::Ptr(new UniformScaleMap(0.05)));
    add("scale_translate", MapBase::Ptr(new ScaleTranslateMap(Vec3d(0.1, 0.2, 0.3), Vec3d(-100.0, 0.7, 1e6 / 3.0))));
    add("uniform_scale_translate", MapBase::Ptr(new UniformScaleTranslateMap(0.1, Vec3d(10.0, -20.0, 1.0 / 3.0))));
    add("unitary", MapBase::Ptr(new UnitaryMap(Vec3d(1.0, 2.0, 3.0), 0.7)));
    add("affine", MapBase::Ptr(new AffineMap(a)));
    Mat4d second(0.25, 0.0, 0.01, 0.0, 0.0, 0.3, 0.0, 0.0, -0.02, 0.0, 0.2, 0.0, -5.0, 2.0, 7.5, 1.0);
    add("frustum", MapBase::Ptr(new NonlinearFrustumMap(
        BBoxd(Vec3d(-4.0, 0.0, 2.0), Vec3d(100.0, 80.0, 60.0)), 0.5, 30.0, MapBase::Ptr(new AffineMap(second)))));
    add("dup", MapBase::Ptr(new UniformScaleMap(2.0)));
    add("dup", MapBase::Ptr(new UniformScaleMap(3.0)));

    // Every metadata type, on the file and on the first grid.
    MetaMap m;
    m.insertMeta("m_bool", BoolMetadata(true));
    m.insertMeta("m_half", HalfMetadata(math::half(1.5f)));
    m.insertMeta("m_float", FloatMetadata(0.1f));
    m.insertMeta("m_double", DoubleMetadata(1.0 / 3.0));
    m.insertMeta("m_int32", Int32Metadata(-7));
    m.insertMeta("m_int64", Int64Metadata(int64_t(1) << 40));
    m.insertMeta("m_string", StringMetadata("hello \xe2\x9c\x93"));
    m.insertMeta("m_vec2i", Vec2IMetadata(Vec2i(1, -2)));
    m.insertMeta("m_vec2s", Vec2SMetadata(Vec2s(0.5f, -0.25f)));
    m.insertMeta("m_vec2d", Vec2DMetadata(Vec2d(1e-300, 2.0)));
    m.insertMeta("m_vec3i", Vec3IMetadata(Vec3i(1, 2, 3)));
    m.insertMeta("m_vec3s", Vec3SMetadata(Vec3s(1.0f, 2.0f, 3.0f)));
    m.insertMeta("m_vec3d", Vec3DMetadata(Vec3d(-1.0, 0.0, 1.0)));
    m.insertMeta("m_vec4i", Vec4IMetadata(Vec4i(1, 2, 3, 4)));
    m.insertMeta("m_vec4s", Vec4SMetadata(Vec4s(1.0f, 2.0f, 3.0f, 4.0f)));
    m.insertMeta("m_vec4d", Vec4DMetadata(Vec4d(1.0, 2.0, 3.0, 4.0)));
    m.insertMeta("m_mat4s", Mat4SMetadata(Mat4s(a)));
    m.insertMeta("m_mat4d", Mat4DMetadata(a));
    UnknownMetadata u("custom_type");
    u.setValue({1, 2, 3, 4, 5});
    m.insertMeta("m_unknown", u);
    UnknownMetadata t("__temporary");
    t.setValue({9, 9});
    m.insertMeta("m_temporary", t);
    for (auto it = m.beginMeta(); it != m.endMeta(); ++it) v[0]->insertMeta(it->first, *it->second);
    v[0]->setVectorType(VEC_CONTRAVARIANT_RELATIVE);
    v[1]->setGridClass(GRID_FOG_VOLUME);
    // The key the reference's reader drops (written by delayed-load code).
    v[2]->insertMeta("file_delayed_load", StringMetadata("dropped on read"));
    write("maps.vdb", v, io::COMPRESS_BLOSC | io::COMPRESS_ACTIVE_MASK, m);
}

int main(int argc, char** argv) {
    if (argc > 1) OUT = std::string(argv[1]) + "/";
    initialize();
    using namespace io;

    struct C { const char* name; uint32_t flags; bool heavy; };
    const C comps[] = {
        {"none", COMPRESS_NONE, false},
        {"zip", COMPRESS_ZIP, true},
        {"mask", COMPRESS_ACTIVE_MASK, true},
        {"zip_mask", COMPRESS_ZIP | COMPRESS_ACTIVE_MASK, true},
        {"blosc", COMPRESS_BLOSC, true},
        {"blosc_mask", COMPRESS_BLOSC | COMPRESS_ACTIVE_MASK, true},
    };
    for (const C& c : comps) write(std::string("types_") + c.name + ".vdb", all_types(c.heavy), c.flags);

    // Zip is never used on level sets: zip and zip_mask would repeat none and mask.
    auto levelset_comp = [](const C& c) { return !(c.flags & COMPRESS_ZIP); };
    for (const C& c : comps) {
        if (!levelset_comp(c)) continue;
        GridPtrVec v{inactive_cases()};
        if (c.flags & COMPRESS_ACTIVE_MASK) v.push_back(sphere());
        write(std::string("levelset_") + c.name + ".vdb", v, c.flags);
    }

    for (uint32_t flags : {uint32_t(COMPRESS_NONE), uint32_t(COMPRESS_ZIP | COMPRESS_ACTIVE_MASK), uint32_t(COMPRESS_BLOSC | COMPRESS_ACTIVE_MASK)}) {
        GridPtrVec v;
        GridPtrVec gs{make<FloatGrid>("float", true)};
        if (flags != COMPRESS_NONE)
            for (auto g : GridPtrVec{make<DoubleGrid>("double", true), make<Vec3SGrid>("vec3s", true),
                                     make<Vec3DGrid>("vec3d", true)}) gs.push_back(g);
        for (auto g : gs) {
            g->setSaveFloatAsHalf(true);
            v.push_back(g);
        }
        std::string n = flags == COMPRESS_NONE ? "none" : (flags & COMPRESS_ZIP) ? "zip_mask" : "blosc_mask";
        write("half_" + n + ".vdb", v, flags);
    }

    maps_file();

    {
        auto a = make<FloatGrid>("a", true);
        GridBase::Ptr b = a->copyGrid(); // shares the tree
        b->setName("b");
        b->setTransform(math::Transform::createLinearTransform(0.5));
        write("instance.vdb", GridPtrVec{a, b}, COMPRESS_BLOSC | COMPRESS_ACTIVE_MASK);
    }
    {
        std::ofstream os(OUT + "stream.vdb", std::ios::binary);
        io::Stream(os).write(GridPtrVec{make<FloatGrid>("float", true), make_mask("mask", true)});
    }

    const CoordBBox around(Coord(-20), Coord(20));
    const CoordBBox upper_tile(Coord(300, 10, 10), Coord(400, 60, 140));
    const CoordBBox lower_tile(Coord(60, 60, 60), Coord(68, 70, 66));
    const CoordBBox root_tile(Coord(8200, 5, 5), Coord(8290, 60, 70));
    const CoordBBox negative(Coord(-4300, 0, 0), Coord(-4100, 150, 100));
    std::vector<Clip> types_clips;
    for (const char* g : {"float", "bool", "mask", "vec3s", "int64"})
        for (auto b : {around, upper_tile, lower_tile, root_tile, negative}) types_clips.push_back({g, b});
    for (const C& c : comps) dump(std::string("types_") + c.name + ".vdb", c.heavy ? types_clips : std::vector<Clip>{});
    for (const C& c : comps) {
        if (!levelset_comp(c)) continue;
        std::vector<Clip> clips;
        if (c.flags & COMPRESS_ACTIVE_MASK) clips = {{"sphere", around}, {"sphere", CoordBBox(Coord(0, 0, 0), Coord(30, 30, 30))},
                                                     {"cases", CoordBBox(Coord(4, 2, 1), Coord(40, 5, 6))}};
        dump(std::string("levelset_") + c.name + ".vdb", clips);
    }
    dump("half_none.vdb", {{"float", upper_tile}});
    for (const char* n : {"zip_mask", "blosc_mask"}) dump(std::string("half_") + n + ".vdb", {{"vec3d", upper_tile}, {"float", around}});
    dump("maps.vdb", {});
    dump("instance.vdb", {});
    dump("stream.vdb", {});
    return 0;
}
