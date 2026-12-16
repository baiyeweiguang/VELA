#pragma once

#include "vela3d/core/budget.hpp"
#include "vela3d/core/types.hpp"

#include <cstddef>
#include <optional>
#include <span>
#include <utility>
#include <vector>

namespace vela3d::core {

[[nodiscard]] Bounds bounds(std::span<const Vec> points, Budget* budget = nullptr, SourceId at = 0);
[[nodiscard]] std::vector<Interval> uncovered(std::vector<Interval> spans, double end,
                                              Budget* budget = nullptr, SourceId at = 0);

// In screen coordinates z is reciprocal perspective depth or negative ortho
// depth. A positive signed distance to depth means this face is nearer.
struct Face {
    Polygon points;
    Bounds box;
    std::vector<Plane> edges;
    Plane depth;
    std::size_t index;
    Paint color;
    double max_depth;
    std::int64_t source{};

    [[nodiscard]] static std::optional<Face> create(Polygon points, std::size_t index,
                                                    Paint color, Budget& budget, SourceId at);
};

// Preorder BVH. A node's skip index points past its entire subtree, so
// traversal can reject a subtree without allocating a stack per query.
class Tree {
public:
    Tree(std::span<const Bounds> boxes, Budget& budget, SourceId at);
    [[nodiscard]] bool overlaps_other(const Bounds& box, std::size_t self) const;

private:
    friend struct Visibility;
    struct Node {
        Bounds box;
        std::size_t begin, count, skip;
    };
    struct Item {
        Bounds box;
        std::size_t index;
    };
    std::vector<Node> nodes_;
    std::vector<Item> items_;
    Budget& budget_;
    SourceId at_;

    Tree(std::span<const Face> faces, Budget& budget, SourceId at);
    void build(std::span<Item> items, std::size_t begin);
    template <typename Visitor>
    bool visit(const Bounds& box, SourceId at, Visitor&& visitor) const;
};

struct Visibility {
public:
    Budget& budget;
    // The frame owns faces and does not modify them during visibility tests.
    Visibility(std::span<const Face> faces, Budget& budget, SourceId at);

    [[nodiscard]] std::vector<const Face*> candidates(const Bounds& box) const;
    [[nodiscard]] std::vector<Polygon> surface(const Face& face, SourceId at, Trace* trace) const;
    struct Segment { Vec a, b; std::int64_t left, right; bool hidden; };
    [[nodiscard]] std::vector<Segment> edge(const Vec& a, const Vec& b, SourceId at, bool trace,
                                            bool include_hidden) const;
    [[nodiscard]] bool visible(const Vec& p, SourceId at) const;

private:
    std::span<const Face> faces_;
    Tree tree_;
};

}  // namespace vela3d::core
