//! What a mesh's vertex layout asks of the lit material's pipeline: triangle IDs (the fallback of
//! GPUs without primitive indices) and merged receivers (a mesh merged from several baked ones,
//! see `baked_lighting::merge`). Shared by `DynLitMaterial::specialize` and
//! `external_specialize_descriptor`, so they cannot drift.

use bevy::asset::Handle;
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::render::render_resource::{RenderPipelineDescriptor, SpecializedMeshPipelineError};
use bevy::shader::{Shader, ShaderDefVal};

use crate::baked_lighting::{
    ATTRIBUTE_RECEIVER, ATTRIBUTE_TRIANGLE_ID, RECEIVER_LOCATION, TRIANGLE_ID_LOCATION,
    primitive_index_supported,
};

/// The attributes of a mesh that change how it is drawn and lit.
#[derive(Clone, Copy, Default)]
pub(super) struct MeshIds {
    /// The mesh carries `ATTRIBUTE_TRIANGLE_ID`: the fragment reads the primitive from it.
    pub triangle_ids: bool,
    /// The mesh carries `ATTRIBUTE_RECEIVER` and the fragment can use it: the tag and the
    /// first triangle come from it.
    pub merged: bool,
}

/// The fragment shader defs of a lit material, shared by `DynLitMaterial::specialize` and
/// `external_shader_defs` so they cannot drift. The quality and the shader features are not
/// defs: they are constants of the generated `dynlight::shared::shaders::variant` module that
/// the lighting imports.
pub(super) fn lit_shader_defs(ids: MeshIds, metallic: bool, external: bool) -> Vec<ShaderDefVal> {
    let mut defs = Vec::new();
    if ids.triangle_ids {
        defs.push("TRIANGLE_ID".into());
    } else if primitive_index_supported() {
        defs.push("PRIMITIVE_INDEX".into());
    }
    if ids.merged {
        defs.push("MERGED_RECEIVERS".into());
    }
    if metallic {
        defs.push("METALLIC_SHADING".into());
    }
    if external {
        defs.push("DYNLIGHT_EXTERNAL".into());
    }
    defs
}

/// What the mesh draws with: adds the attributes it has to the vertex buffer and the matching
/// defs to the vertex shader, and otherwise gives the main pass Bevy's vertex shader. The
/// prepass shares `specialize` but keeps Bevy's prepass vertex shader.
pub(super) fn use_mesh_ids(
    mesh_vertex_shader: &Handle<Shader>,
    descriptor: &mut RenderPipelineDescriptor,
    layout: &MeshVertexBufferLayoutRef,
) -> Result<MeshIds, SpecializedMeshPipelineError> {
    let main_pass = descriptor
        .vertex
        .shader_defs
        .contains(&"MESH_PIPELINE".into());
    let triangle_ids = main_pass && layout.0.contains(ATTRIBUTE_TRIANGLE_ID);
    let merged = main_pass
        && layout.0.contains(ATTRIBUTE_RECEIVER)
        && (triangle_ids || primitive_index_supported());
    if triangle_ids || merged {
        let mut wanted = Vec::new();
        if triangle_ids {
            wanted.push(ATTRIBUTE_TRIANGLE_ID.at_shader_location(TRIANGLE_ID_LOCATION));
            descriptor.vertex.shader_defs.push("TRIANGLE_ID".into());
        }
        if merged {
            wanted.push(ATTRIBUTE_RECEIVER.at_shader_location(RECEIVER_LOCATION));
            descriptor
                .vertex
                .shader_defs
                .push("MERGED_RECEIVERS".into());
        }
        let extra = layout.0.get_layout(&wanted)?;
        descriptor.vertex.buffers[0]
            .attributes
            .extend(extra.attributes);
    } else if main_pass {
        descriptor.vertex.shader = mesh_vertex_shader.clone();
    }
    Ok(MeshIds {
        triangle_ids,
        merged,
    })
}
