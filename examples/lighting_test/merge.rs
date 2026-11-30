//! `--merge`: once the bake is applied and every baked mesh has its receiver tag, the baked
//! meshes of each material are merged into one mesh (`merge_receivers`) and the sources are
//! hidden. Every triangle keeps its own baked record, so the frame must look the same as the
//! unmerged one (`tests/gpu_baselines.rs`). The merged entity has no `BakeStatic`, so the baked
//! lighting never tags it; the sources stay alive, hidden, and keep their tags.

use std::collections::BTreeMap;

use bevy::mesh::MeshTag;
use bevy::prelude::*;
use dynlight::bake::BakeFinished;
use dynlight::baked_lighting::{
    AppliedBake, BakedReceiver, MergePart, accepts_merge, merge_receivers, triangle_ids_wanted,
};
use dynlight::prelude::*;
use dynlight::shared::ResolvedBakeId;

use crate::support;

/// Frames the bake and the receiver tags must hold still before the merge, so a bake that is
/// still being applied does not leave stale tags in the merged mesh.
const STABLE_FRAMES: u32 = 5;

pub fn plugin(app: &mut App) {
    if !support::flag("--merge") {
        return;
    }
    app.insert_resource(Wait {
        bake_pending: support::flag("--bake"),
        stable: 0,
        done: false,
    })
    .add_systems(Update, merge_baked_meshes);
}

#[derive(Resource)]
struct Wait {
    /// A `--bake` is still running; its tags are not final.
    bake_pending: bool,
    stable: u32,
    done: bool,
}

type Source<'a> = (
    Entity,
    &'a Mesh3d,
    &'a MeshMaterial3d<DynLitMaterial>,
    &'a GlobalTransform,
    &'a MeshTag,
);

/// Baked entities the baked lighting has not tagged (yet).
type Untagged = (With<ResolvedBakeId>, With<Mesh3d>, Without<BakedReceiver>);

#[allow(clippy::too_many_arguments)]
fn merge_baked_meshes(
    mut commands: Commands,
    mut wait: ResMut<Wait>,
    mut finished: MessageReader<BakeFinished>,
    applied: Res<AppliedBake>,
    settings: Res<DynamicLightingSettings>,
    mut meshes: ResMut<Assets<Mesh>>,
    sources: Query<Source, With<BakedReceiver>>,
    untagged: Query<(), Untagged>,
) {
    if wait.done {
        return;
    }
    if finished.read().count() > 0 {
        wait.bake_pending = false;
        wait.stable = 0;
    }
    if wait.bake_pending || applied.is_changed() || sources.is_empty() || !untagged.is_empty() {
        wait.stable = 0;
        return;
    }
    wait.stable += 1;
    if wait.stable < STABLE_FRAMES {
        return;
    }

    let mut groups: BTreeMap<AssetId<DynLitMaterial>, (Handle<DynLitMaterial>, Vec<Source>)> =
        BTreeMap::new();
    for source in &sources {
        let (_, mesh, material, ..) = source;
        if meshes.get(&mesh.0).is_some_and(accepts_merge) {
            groups
                .entry(material.0.id())
                .or_insert_with(|| (material.0.clone(), Vec::new()))
                .1
                .push(source);
        }
    }

    let triangle_ids = triangle_ids_wanted(&settings);
    let mut merged = 0;
    for (material, group) in groups.into_values() {
        let built = {
            let parts: Vec<MergePart> = group
                .iter()
                .filter_map(|(_, mesh, _, transform, tag)| {
                    Some(MergePart {
                        mesh: meshes.get(&mesh.0)?,
                        transform: transform.affine(),
                        tag: tag.value,
                    })
                })
                .collect();
            merge_receivers(&parts, triangle_ids)
        };
        match built {
            Ok(mesh) => {
                commands.spawn((
                    Name::new("Merged receivers"),
                    Mesh3d(meshes.add(mesh)),
                    MeshMaterial3d(material),
                ));
                for (entity, ..) in &group {
                    commands.entity(*entity).insert(Visibility::Hidden);
                }
                merged += group.len();
            }
            Err(error) => warn!("merge: a group stays unmerged: {error}"),
        }
    }
    info!("merged {merged} baked meshes");
    wait.done = true;
}
