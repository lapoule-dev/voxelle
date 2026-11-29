// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev
//
// Oracle for voxelle-grid's maps: builds one map of each kind with the
// reference library and prints, for a fixed set of points, the forward and
// the inverse map. Every double is printed as the 16 hex digits of its bits.
// Test-only: built and run in docker/Dockerfile.oracle, never shipped.

#include <openvdb/openvdb.h>
#include <openvdb/math/Maps.h>

#include <cinttypes>
#include <cstdio>
#include <cstring>
#include <vector>

using namespace openvdb;
using namespace openvdb::math;

static void hex(double d) {
    uint64_t u;
    std::memcpy(&u, &d, 8);
    std::printf(" %016" PRIx64, u);
}
static void hex3(const Vec3d& v) { hex(v.x()); hex(v.y()); hex(v.z()); }
static void hex16(const Mat4d& m) {
    for (int r = 0; r < 4; ++r)
        for (int c = 0; c < 4; ++c) hex(m(r, c));
}

// splitmix64, for points that are the same on every run.
static uint64_t s = 0x9e3779b97f4a7c15ull;
static uint64_t next() {
    uint64_t z = (s += 0x9e3779b97f4a7c15ull);
    z = (z ^ (z >> 30)) * 0xbf58476d1ce4e5b9ull;
    z = (z ^ (z >> 27)) * 0x94d049bb133111ebull;
    return z ^ (z >> 31);
}
static double unit() { return double(next() >> 11) * (1.0 / 9007199254740992.0); }

static std::vector<Vec3d> sample_points() {
    std::vector<Vec3d> p;
    for (int x = -2; x <= 2; ++x)
        for (int y = -1; y <= 1; ++y) p.emplace_back(x, y, 3 - x);
    p.emplace_back(2147483647.0, -2147483648.0, 1.0);
    p.emplace_back(0.5, -0.5, 1e-300);
    for (int i = 0; i < 48; ++i) {
        double sc = (i % 3 == 0) ? 1e6 : (i % 3 == 1) ? 100.0 : 1.0;
        p.emplace_back((unit() * 2 - 1) * sc, (unit() * 2 - 1) * sc, unit() * sc);
    }
    return p;
}

static void dump(const MapBase& m) {
    for (const Vec3d& p : sample_points()) {
        std::printf("p");
        hex3(p);
        hex3(m.applyMap(p));
        hex3(m.applyInverseMap(p));
        std::printf("\n");
    }
}

int main() {
    openvdb::initialize();
    Mat4d a(0.9, 0.1, -0.2, 0.0,
            -0.3, 1.1, 0.05, 0.0,
            0.2, -0.15, 0.7, 0.0,
            12.5, -3.25, 1000.125, 1.0);
    Mat4d second(0.25, 0.0, 0.01, 0.0,
                 0.0, 0.3, 0.0, 0.0,
                 -0.02, 0.0, 0.2, 0.0,
                 -5.0, 2.0, 7.5, 1.0);

    {
        Vec3d t(1.5, -2.25, 1e5 + 0.1);
        TranslationMap m(t);
        std::printf("map TranslationMap"); hex3(t); std::printf("\n"); dump(m);
    }
    {
        Vec3d sc(0.1, 0.3, 7.0);
        ScaleMap m(sc);
        std::printf("map ScaleMap"); hex3(sc); std::printf("\n"); dump(m);
    }
    {
        double sc = 0.05;
        UniformScaleMap m(sc);
        std::printf("map UniformScaleMap"); hex(sc); std::printf("\n"); dump(m);
    }
    {
        Vec3d sc(0.1, 0.2, 0.3), t(-100.0, 0.7, 1e6 / 3.0);
        ScaleTranslateMap m(sc, t);
        std::printf("map ScaleTranslateMap"); hex3(sc); hex3(t); std::printf("\n"); dump(m);
    }
    {
        double sc = 0.1;
        Vec3d t(10.0, -20.0, 1.0 / 3.0);
        UniformScaleTranslateMap m(sc, t);
        std::printf("map UniformScaleTranslateMap"); hex(sc); hex3(t); std::printf("\n"); dump(m);
    }
    {
        UnitaryMap m(Vec3d(1.0, 2.0, 3.0), 0.7);
        std::printf("map UnitaryMap"); hex16(m.getAffineMap()->getMat4()); std::printf("\n"); dump(m);
    }
    {
        AffineMap m(a);
        std::printf("map AffineMap"); hex16(m.getMat4()); std::printf("\n"); dump(m);
    }
    {
        BBoxd bb(Vec3d(-4.0, 0.0, 2.0), Vec3d(100.0, 80.0, 60.0));
        double taper = 0.5, depth = 30.0;
        NonlinearFrustumMap m(bb, taper, depth, MapBase::Ptr(new AffineMap(second)));
        std::printf("map NonlinearFrustumMap");
        hex3(bb.min()); hex3(bb.max()); hex(taper); hex(depth); hex16(m.secondMap().getMat4());
        std::printf("\n");
        dump(m);
    }
    return 0;
}
