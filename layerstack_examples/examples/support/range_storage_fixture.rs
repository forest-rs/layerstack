// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Authors the gallery used by the range storage example.

use std::error::Error;
use std::sync::Arc;

use layerstack::{
    EditTarget, InMemoryStore, Layer, LayerId, LayerOffset, ListPosition, LiveStage,
    PayloadLoadRules, PropertySpec, PropertyType, Reference, ReferenceTarget, StageOptions, Value,
    Variability,
};
use layerstack_io::usdc::save_usdc;
use layerstack_io::usdz::{PackageFile, write_usdz};
use layerstack_schemas::materialx::{PbrMaterialInputs, define_pbr_material};
use layerstack_schemas::usd_geom::{Mesh, Scope, Xform, XformableEdit};
use layerstack_schemas::usd_shade::MaterialBindingApi;
use layerstack_schemas::{MaterialPurpose, SchemaEdit, XformOpPrecision};

const ROOT_MEMBER: &str = "scenes/scene.usdc";
pub(super) const ROOT_ID: LayerId = LayerId(1);
pub(super) const MESH_ID: LayerId = LayerId(2);
pub(super) const GRID_SIDE: u16 = 100;
pub(super) const VERTEX_COUNT: i32 = (GRID_SIDE as i32) * (GRID_SIDE as i32);

/// Archive and expected sizes for the transport checks.
pub(super) struct GalleryArchive {
    pub(super) bytes: Vec<u8>,
    pub(super) root_size: usize,
    pub(super) selected_member: String,
    pub(super) selected_size: usize,
}

pub(super) fn build_gallery() -> Result<GalleryArchive, Box<dyn Error>> {
    let root = root_usdc()?;
    let meshes = GALLERY
        .iter()
        .map(|spec| Ok((spec.package_member(), mesh_usdc(spec)?)))
        .collect::<Result<Vec<_>, Box<dyn Error>>>()?;
    let files = std::iter::once(PackageFile::new(ROOT_MEMBER, &root))
        .chain(
            meshes
                .iter()
                .map(|(name, bytes)| PackageFile::new(name, bytes)),
        )
        .collect::<Vec<_>>();
    Ok(GalleryArchive {
        bytes: write_usdz(&files)?,
        root_size: root.len(),
        selected_member: meshes[0].0.clone(),
        selected_size: meshes[0].1.len(),
    })
}

pub(super) struct MeshSpec {
    pub(super) name: &'static str,
    pub(super) offset: f64,
    slope: f32,
    color: [f32; 3],
}

pub(super) const GALLERY: [MeshSpec; 4] = [
    MeshSpec {
        name: "Sculpture",
        offset: 0.0,
        slope: 0.5,
        color: [0.72, 0.45, 0.20],
    },
    MeshSpec {
        name: "Terrain",
        offset: 12.0,
        slope: 0.25,
        color: [0.24, 0.25, 0.27],
    },
    MeshSpec {
        name: "Canopy",
        offset: 24.0,
        slope: 1.0,
        color: [0.18, 0.44, 0.21],
    },
    MeshSpec {
        name: "Archway",
        offset: 36.0,
        slope: 0.125,
        color: [0.88, 0.86, 0.82],
    },
];

impl MeshSpec {
    pub(super) fn prim(&self) -> String {
        format!("/World/{}", self.name)
    }

    pub(super) fn material(&self) -> String {
        format!("/World/Looks/{}", self.name)
    }

    fn member(&self) -> String {
        format!("meshes/{}.usdc", self.name)
    }

    fn package_member(&self) -> String {
        format!("scenes/{}", self.member())
    }

    pub(super) fn point(&self, x: u16, z: u16) -> [f32; 3] {
        let x = f32::from(x) * 0.125;
        [x, x * self.slope, f32::from(z) * 0.125]
    }

    pub(super) fn extent(&self) -> [[f32; 3]; 2] {
        [self.point(0, 0), self.point(GRID_SIDE - 1, GRID_SIDE - 1)]
    }
}

fn save_layer(store: &InMemoryStore, id: LayerId) -> Result<Vec<u8>, Box<dyn Error>> {
    Ok(save_usdc(
        store.layer(id).expect("authored fixture layer"),
        store.tokens(),
        store.paths(),
    )?)
}

fn mesh_usdc(spec: &MeshSpec) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut points = Vec::new();
    for z in 0..GRID_SIDE {
        for x in 0..GRID_SIDE {
            points.push(spec.point(x, z));
        }
    }
    let normal_length = (1.0 + spec.slope * spec.slope).sqrt();
    let normals = vec![[-spec.slope / normal_length, 1.0 / normal_length, 0.0]; points.len()];

    let side = i32::from(GRID_SIDE);
    let mut face_counts = Vec::new();
    let mut face_indices = Vec::new();
    for z in 0..side - 1 {
        for x in 0..side - 1 {
            let first = z * side + x;
            face_counts.push(4);
            face_indices.extend([first, first + side, first + side + 1, first + 1]);
        }
    }

    let mut store = InMemoryStore::default();
    store.insert_layer(Layer::new(MESH_ID));
    let options = StageOptions {
        schemas: Some(Arc::new(layerstack_schemas::openusd(store.tokens()))),
        ..StageOptions::default()
    };
    let mut live = LiveStage::compose(&mut store, MESH_ID, options);
    let prim = store.path("/Mesh");
    let mut edit =
        SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(MESH_ID)).unwrap();
    let mesh = Mesh::define(&mut edit, prim)?;
    mesh.set_points_owned(&mut edit, points);
    mesh.set_normals_owned(&mut edit, normals);
    mesh.set_face_vertex_counts_owned(&mut edit, face_counts);
    mesh.set_face_vertex_indices_owned(&mut edit, face_indices);
    let tx = edit.finish();
    live.apply(&mut store, &tx)?;
    save_layer(&store, MESH_ID)
}

fn root_usdc() -> Result<Vec<u8>, Box<dyn Error>> {
    let mut store = InMemoryStore::default();
    let mut root = Layer::new(ROOT_ID);
    root.set_default_prim(Some(store.tokens().intern("World")));
    store.insert_layer(root);
    let options = StageOptions {
        schemas: Some(Arc::new(layerstack_schemas::openusd(store.tokens()))),
        load_rules: PayloadLoadRules::load_none(),
        ..StageOptions::default()
    };
    let mut live = LiveStage::compose(&mut store, ROOT_ID, options);
    let world = store.path("/World");
    let looks = store.path("/World/Looks");
    let payload_prim = store.path("/Mesh");
    let prim_paths = GALLERY.each_ref().map(|spec| store.path(&spec.prim()));
    let material_paths = GALLERY.each_ref().map(|spec| store.path(&spec.material()));

    let target = EditTarget::for_layer(ROOT_ID);
    let mut edit = SchemaEdit::new(live.stage(), &mut store, target.clone()).unwrap();
    Xform::define(&mut edit, world)?;
    Scope::define(&mut edit, looks)?;
    for ((spec, prim), material) in GALLERY.iter().zip(prim_paths).zip(material_paths) {
        let pbr = define_pbr_material(
            &mut edit,
            material,
            PbrMaterialInputs {
                base_color: spec.color,
                roughness: 0.5,
                metallic: 0.0,
                opacity: 1.0,
            },
        )?;
        Mesh::define(&mut edit, prim)?.set_extent(&mut edit, &spec.extent());
        XformableEdit::new(&edit, prim)?
            .expect("defined mesh is transformable")
            .add_translate_op(&mut edit, XformOpPrecision::Double)
            .expect("valid translate op")
            .set(&mut edit, [spec.offset, 0.0, 0.0])
            .expect("double translation matches the op");
        MaterialBindingApi::apply(&mut edit, prim)?.bind(
            &mut edit,
            pbr.material.path(),
            None,
            &MaterialPurpose::All,
        )?;
    }

    let mut tx = edit.finish();
    for (spec, prim) in GALLERY.iter().zip(prim_paths) {
        let vertex_count = store.property_path(&format!("{}.mesh:vertexCount", spec.prim()));
        let mut attribute =
            PropertySpec::typed_attribute(PropertyType::parse("int").expect("USD int type"));
        attribute.custom = true;
        attribute.variability = Variability::Uniform;
        attribute.default = Some(Value::Int(VERTEX_COUNT));
        tx.create_property(target.property(vertex_count), attribute);
        tx.add_payload(
            target.prim(prim),
            Reference::deferred(
                ROOT_ID,
                format!("./{}", spec.member()),
                ReferenceTarget::Prim(payload_prim),
                LayerOffset::IDENTITY,
            ),
            ListPosition::BackOfPrepend,
        );
    }
    live.apply(&mut store, &tx)?;
    save_layer(&store, ROOT_ID)
}
