//! The lit material ([`DynLitMaterial`]) and the WESL lighting composition that calls into the
//! other slices' shader modules.
//!
//! Shader modules: `dynlight::surface::shaders::{bindings, light_processor, sky_light, lighting,
//! dynlit}`;
//! `dynlit_vertex` is the vertex shader of meshes with triangle IDs or merged receivers. [`external`](DynLightBindings)
//! lets a material that is not a `DynLitMaterial` use the same lighting. [`mirror`] is a CPU
//! reference of Metallic shading's per-light specular term.

mod alpha_mask;
mod bake_albedo;
mod bake_surface;
mod external;
#[cfg(test)]
mod external_tests;
mod material;
mod mesh_ids;
pub mod mirror;
mod pending;
mod reflection;
#[cfg(test)]
mod shader_tests;
mod shared_arrays;
mod unbaked;

use bevy::asset::{AssetEventSystems, AssetPlugin, embedded_asset};
use bevy::pbr::MaterialPlugin;
use bevy::prelude::*;
use bevy::shader::load_shader_library;

pub use alpha_mask::{DerivedAlphaMask, material_alpha};
pub use bake_albedo::{DerivedAlbedo, material_albedo};
pub use bake_surface::{ExternalBakeExtension, ExternalBakeMaterial};
pub use external::{
    DynLightBindings, ExternalLightingPlugin, SCENE_BINDING_BASE, SCENE_BINDINGS,
    external_shader_defs, external_specialize, external_specialize_descriptor,
    external_vertex_shader,
};
pub use material::{DynLitKey, DynLitMaterial, DynLitUniform, ShadingModel, flags};
pub use reflection::Reflection;

use crate::realtime_shadows::CasterMaterialPlugin;
use crate::shared::shaders_available;

pub struct SurfacePlugin;

impl Plugin for SurfacePlugin {
    fn build(&self, app: &mut App) {
        // Materials need the asset server; headless apps (bake tools, servers, tests) skip them.
        // The entry shader must be registered before the material pipeline loads it.
        if app.is_plugin_added::<AssetPlugin>() {
            embedded_asset!(app, "shaders/dynlit.wesl");
            embedded_asset!(app, "shaders/dynlit_vertex.wesl");
            embedded_asset!(app, "shaders/dynlit_prepass.wesl");
            app.add_plugins((
                MaterialPlugin::<DynLitMaterial>::default(),
                CasterMaterialPlugin::<DynLitMaterial>::default(),
            ));
        }
    }

    fn finish(&self, app: &mut App) {
        let world = app.world();
        if world.contains_resource::<Assets<DynLitMaterial>>()
            && world.contains_resource::<Assets<Image>>()
        {
            // Before the bake snapshots the scene in `PostUpdate`.
            app.add_systems(
                Update,
                (
                    alpha_mask::sync_alpha_masks::<DynLitMaterial>,
                    bake_albedo::sync_bake_albedos::<DynLitMaterial>,
                    pending::sync_surface_pending::<DynLitMaterial>,
                    shared_arrays::rebind_shared_arrays::<DynLitMaterial>,
                ),
            )
            .add_systems(
                PostUpdate,
                (
                    unbaked::note_unbaked_meshes::<DynLitMaterial>,
                    reflection::give_cubes_array_views.after(AssetEventSystems),
                ),
            );
        }
        if shaders_available(app) {
            load_shader_library!(app, "shaders/bindings.wesl");
            load_shader_library!(app, "shaders/brdf.wesl");
            load_shader_library!(app, "shaders/light_processor.wesl");
            load_shader_library!(app, "shaders/sky_light.wesl");
            load_shader_library!(app, "shaders/lighting.wesl");
            load_shader_library!(app, "shaders/shade.wesl");
        }
    }
}
