//! Not ACE: the server keeps only the parts of a decoded model it reads.
//!
//! ACE caches every `GfxObj` and `Environment` whole. The server never draws, so before a model
//! goes into the cache ([`crate::DatDatabase::read_from_dat`]) it drops what only drawing reads:
//! surfaces, texture coordinates, the drawing polygons and all of the drawing BSP but its root.
//! What stays is what physics and placement read (`physics::convert`, `physics::land_source`,
//! `BuildingObj.GetMinZ`): every vertex position (the bounding box and the lowest Z cover all of
//! them), the physics polygons and BSP, the cell BSP, the cell polygons a portal names by index,
//! the drawing BSP's root sphere and the degrade id. DDD sends the raw dat bytes, not these.

use dereth_assets::common::{BspNode, BspTree, Polygon, VertexArray};
use dereth_assets::{Environment, GfxObj};

/// Drop a graphics object's drawing-only data.
pub fn strip_gfx_obj(g: &mut GfxObj) {
    g.surfaces = Vec::new();
    strip_vertices(&mut g.vertex_array);
    strip_polygons(&mut g.physics_polygons);
    if let Some(t) = &mut g.physics_bsp {
        t.nodes.shrink_to_fit();
    }
    g.polygons = Vec::new();
    // Only the root's sphere is read (`drawing_sphere`).
    g.drawing_bsp = g.drawing_bsp.as_ref().map(|t| BspTree {
        nodes: t
            .nodes
            .first()
            .map(|n| BspNode {
                tag: n.tag,
                plane: n.plane,
                sphere: n.sphere,
                leaf_index: n.leaf_index,
                solid: n.solid,
                ..BspNode::default()
            })
            .into_iter()
            .collect(),
    });
}

/// Drop an environment's drawing-only data. The cell polygons stay in place, without their
/// texture coordinates, because a portal names its polygon by index.
pub fn strip_environment(e: &mut Environment) {
    for cs in &mut e.cells {
        strip_vertices(&mut cs.vertex_array);
        strip_polygons(&mut cs.polygons);
        strip_polygons(&mut cs.physics_polygons);
        cs.cell_bsp.nodes.shrink_to_fit();
        cs.physics_bsp.nodes.shrink_to_fit();
        cs.drawing_bsp = None;
    }
    e.cells.shrink_to_fit();
}

fn strip_vertices(va: &mut VertexArray) {
    for v in &mut va.vertices {
        v.uvs = Vec::new();
    }
    va.vertices.shrink_to_fit();
}

fn strip_polygons(polygons: &mut Vec<Polygon>) {
    for p in polygons.iter_mut() {
        p.pos_uv_indices = None;
        p.neg_uv_indices = None;
    }
    polygons.shrink_to_fit();
}
