//! Merging baked meshes into one, each triangle keeping its own baked record.
//!
//! Baked data is found by a receiver tag (`MeshTag`) and the triangle's index in the mesh's draw
//! order. A merged mesh carries both per corner as [`ATTRIBUTE_RECEIVER`]: `x` is the tag of the
//! source mesh, `y` the index of the source's first triangle in the merged draw order. Under
//! `MERGED_RECEIVERS` the fragment shader takes the tag from `x` and subtracts `y` from the
//! primitive index, so the lookup lands on the source's record, triangle for triangle. With
//! triangle IDs (GPUs without primitive indices) the merged mesh is de-indexed, each corner's ID
//! is the triangle's index in its source and `y` is 0.
//!
//! Texel lookups use the lightmap UV only, so baking a transform into the vertices keeps them
//! right. A mirroring transform flips the winding of every triangle to keep its facing.

use bevy::asset::RenderAssetUsages;
use bevy::math::{Affine3A, Mat3A, Vec3};
use bevy::mesh::{Indices, PrimitiveTopology, VertexAttributeValues};
use bevy::prelude::*;

use super::triangle_ids::{ATTRIBUTE_RECEIVER, ATTRIBUTE_TRIANGLE_ID};

/// One mesh to merge.
#[derive(Clone, Copy, Debug)]
pub struct MergePart<'a> {
    pub mesh: &'a Mesh,
    /// Maps the part's local space into the merged mesh's.
    pub transform: Affine3A,
    /// The part's receiver tag (`MeshTag`), 0 when it has no bake.
    pub tag: u32,
}

/// Why a set of meshes can't be merged.
#[derive(Debug, PartialEq, Eq)]
pub enum MergeError {
    Empty,
    NotTriangleList,
    NoCpuData,
    MissingNormals,
    MixedTangents,
    /// An attribute or format the merge doesn't handle, or a broken mesh.
    Unsupported(&'static str),
}

impl core::fmt::Display for MergeError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Empty => write!(f, "there are no meshes to merge"),
            Self::NotTriangleList => write!(f, "a mesh is not a triangle list"),
            Self::NoCpuData => write!(f, "a mesh keeps no CPU copy of its vertices"),
            Self::MissingNormals => write!(f, "a mesh has no normals"),
            Self::MixedTangents => write!(f, "only some of the meshes have tangents"),
            Self::Unsupported(what) => write!(f, "a mesh has an unsupported {what}"),
        }
    }
}

impl core::error::Error for MergeError {}

/// A part's vertex data, borrowed, and its triangles in draw order.
struct Source<'a> {
    positions: &'a [[f32; 3]],
    normals: &'a [[f32; 3]],
    uv0: Option<&'a [[f32; 2]]>,
    uv1: Option<&'a [[f32; 2]]>,
    colors: Option<Vec<[f32; 4]>>,
    tangents: Option<&'a [[f32; 4]]>,
    triangles: Vec<[u32; 3]>,
}

fn f32x2<'a>(
    v: &'a VertexAttributeValues,
    name: &'static str,
) -> Result<&'a [[f32; 2]], MergeError> {
    match v {
        VertexAttributeValues::Float32x2(v) => Ok(v),
        _ => Err(MergeError::Unsupported(name)),
    }
}

fn f32x3<'a>(
    v: &'a VertexAttributeValues,
    name: &'static str,
) -> Result<&'a [[f32; 3]], MergeError> {
    match v {
        VertexAttributeValues::Float32x3(v) => Ok(v),
        _ => Err(MergeError::Unsupported(name)),
    }
}

fn f32x4<'a>(
    v: &'a VertexAttributeValues,
    name: &'static str,
) -> Result<&'a [[f32; 4]], MergeError> {
    match v {
        VertexAttributeValues::Float32x4(v) => Ok(v),
        _ => Err(MergeError::Unsupported(name)),
    }
}

fn colors(v: &VertexAttributeValues, name: &'static str) -> Result<Vec<[f32; 4]>, MergeError> {
    match v {
        VertexAttributeValues::Float32x4(v) => Ok(v.clone()),
        VertexAttributeValues::Float32x3(v) => {
            Ok(v.iter().map(|c| [c[0], c[1], c[2], 1.0]).collect())
        }
        VertexAttributeValues::Unorm8x4(v) => Ok(v
            .iter()
            .map(|c| c.map(|channel| f32::from(channel) / 255.0))
            .collect()),
        _ => Err(MergeError::Unsupported(name)),
    }
}

fn read(mesh: &Mesh) -> Result<Source<'_>, MergeError> {
    if mesh.primitive_topology() != PrimitiveTopology::TriangleList {
        return Err(MergeError::NotTriangleList);
    }
    let attributes = mesh.try_attributes().map_err(|_| MergeError::NoCpuData)?;
    let (mut positions, mut normals, mut uv0, mut uv1, mut color, mut tangents) =
        (None, None, None, None, None, None);
    for (attribute, values) in attributes {
        let (id, name) = (attribute.id, attribute.name);
        if id == Mesh::ATTRIBUTE_POSITION.id {
            positions = Some(f32x3(values, name)?);
        } else if id == Mesh::ATTRIBUTE_NORMAL.id {
            normals = Some(f32x3(values, name)?);
        } else if id == Mesh::ATTRIBUTE_UV_0.id {
            uv0 = Some(f32x2(values, name)?);
        } else if id == Mesh::ATTRIBUTE_UV_1.id {
            uv1 = Some(f32x2(values, name)?);
        } else if id == Mesh::ATTRIBUTE_COLOR.id {
            color = Some(colors(values, name)?);
        } else if id == Mesh::ATTRIBUTE_TANGENT.id {
            tangents = Some(f32x4(values, name)?);
        } else if id != ATTRIBUTE_TRIANGLE_ID.id {
            return Err(MergeError::Unsupported(name));
        }
    }
    let positions = positions.ok_or(MergeError::NoCpuData)?;
    let normals = normals.ok_or(MergeError::MissingNormals)?;
    let count = positions.len();
    let lengths = [
        normals.len(),
        uv0.map_or(count, <[_]>::len),
        uv1.map_or(count, <[_]>::len),
        color.as_ref().map_or(count, Vec::len),
        tangents.map_or(count, <[_]>::len),
    ];
    if lengths.iter().any(|&length| length != count) {
        return Err(MergeError::Unsupported("attribute length"));
    }
    let corners: Vec<u32> = match mesh
        .try_indices_option()
        .map_err(|_| MergeError::NoCpuData)?
    {
        Some(indices) => indices.iter().map(|index| index as u32).collect(),
        None => (0..count as u32).collect(),
    };
    let (triangles, rest) = corners.as_chunks::<3>();
    if !rest.is_empty() || corners.iter().any(|&corner| corner as usize >= count) {
        return Err(MergeError::Unsupported("index list"));
    }
    let triangles = triangles.to_vec();
    Ok(Source {
        positions,
        normals,
        uv0,
        uv1,
        colors: color,
        tangents,
        triangles,
    })
}

/// Whether [`merge_receivers`] can take `mesh`: a triangle list with CPU positions and normals
/// and no attribute the merge doesn't handle.
pub fn accepts_merge(mesh: &Mesh) -> bool {
    read(mesh).is_ok()
}

/// A part's transform as the merge applies it.
struct Placement {
    linear: Mat3A,
    normal: Mat3A,
    affine: Affine3A,
    mirrored: bool,
}

impl Placement {
    fn new(transform: Affine3A) -> Result<Self, MergeError> {
        let determinant = transform.matrix3.determinant();
        if !determinant.is_finite() || determinant == 0.0 {
            return Err(MergeError::Unsupported("transform"));
        }
        Ok(Self {
            linear: transform.matrix3,
            normal: transform.matrix3.inverse().transpose(),
            affine: transform,
            mirrored: determinant < 0.0,
        })
    }

    /// The corners of a triangle in the winding that keeps its facing.
    fn corners(&self, [a, b, c]: [u32; 3]) -> [u32; 3] {
        if self.mirrored { [a, c, b] } else { [a, b, c] }
    }
}

/// Which optional attributes the merged mesh has.
#[derive(Clone, Copy)]
struct Wanted {
    uv1: bool,
    color: bool,
    tangent: bool,
}

#[derive(Default)]
struct Output {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uv0: Vec<[f32; 2]>,
    uv1: Vec<[f32; 2]>,
    colors: Vec<[f32; 4]>,
    tangents: Vec<[f32; 4]>,
    indices: Vec<u32>,
    triangle_ids: Vec<u32>,
    receivers: Vec<[u32; 2]>,
}

impl Output {
    /// Appends vertex `v` of `source`, placed.
    fn push(&mut self, source: &Source, place: &Placement, v: usize, want: Wanted) {
        self.positions.push(
            place
                .affine
                .transform_point3(Vec3::from(source.positions[v]))
                .to_array(),
        );
        let normal = place.normal * Vec3::from(source.normals[v]);
        self.normals.push(normal.normalize_or_zero().to_array());
        let uv0 = source.uv0.map_or([0.0; 2], |uvs| uvs[v]);
        self.uv0.push(uv0);
        if want.uv1 {
            self.uv1.push(source.uv1.map_or(uv0, |uvs| uvs[v]));
        }
        if want.color {
            self.colors
                .push(source.colors.as_ref().map_or([1.0; 4], |colors| colors[v]));
        }
        if let (true, Some(tangents)) = (want.tangent, source.tangents) {
            let [x, y, z, w] = tangents[v];
            let tangent = (place.linear * Vec3::new(x, y, z)).normalize_or_zero();
            let w = if place.mirrored { -w } else { w };
            self.tangents.push([tangent.x, tangent.y, tangent.z, w]);
        }
    }
}

/// One mesh from `parts`, each triangle still finding its own part's baked record (see the
/// module doc). Parts keep their order and their triangles' draw order. `triangle_ids` de-indexes
/// the result and numbers each part's triangles from 0, for GPUs without primitive indices.
///
/// The game passes each part's `MeshTag` value, which `tag_receivers` has already checked
/// against the mesh's content hash. `ATTRIBUTE_TRIANGLE_ID` on a source is ignored.
pub fn merge_receivers(parts: &[MergePart], triangle_ids: bool) -> Result<Mesh, MergeError> {
    if parts.is_empty() {
        return Err(MergeError::Empty);
    }
    let sources: Vec<Source> = parts
        .iter()
        .map(|part| read(part.mesh))
        .collect::<Result<_, _>>()?;
    let with_tangents = sources.iter().filter(|s| s.tangents.is_some()).count();
    if with_tangents != 0 && with_tangents != sources.len() {
        return Err(MergeError::MixedTangents);
    }
    let want = Wanted {
        uv1: sources.iter().any(|s| s.uv1.is_some()),
        color: sources.iter().any(|s| s.colors.is_some()),
        tangent: with_tangents != 0,
    };

    let mut out = Output::default();
    let mut base = 0u32;
    for (part, source) in parts.iter().zip(&sources) {
        let place = Placement::new(part.transform)?;
        if triangle_ids {
            for (k, triangle) in source.triangles.iter().enumerate() {
                for corner in place.corners(*triangle) {
                    out.push(source, &place, corner as usize, want);
                    out.triangle_ids.push(k as u32);
                    out.receivers.push([part.tag, 0]);
                }
            }
        } else {
            let first = out.positions.len() as u32;
            for v in 0..source.positions.len() {
                out.push(source, &place, v, want);
                out.receivers.push([part.tag, base]);
            }
            for triangle in &source.triangles {
                let [a, b, c] = place.corners(*triangle);
                out.indices.extend([first + a, first + b, first + c]);
            }
            base += source.triangles.len() as u32;
        }
    }

    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, out.positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, out.normals)
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, out.uv0)
    .with_inserted_attribute(ATTRIBUTE_RECEIVER, out.receivers);
    if want.uv1 {
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, out.uv1);
    }
    if want.color {
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, out.colors);
    }
    if want.tangent {
        mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, out.tangents);
    }
    if triangle_ids {
        mesh.insert_attribute(ATTRIBUTE_TRIANGLE_ID, out.triangle_ids);
    } else {
        mesh.insert_indices(Indices::U32(out.indices));
    }
    Ok(mesh)
}

#[cfg(test)]
#[path = "merge_tests.rs"]
mod tests;
