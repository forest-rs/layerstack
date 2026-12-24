// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Define a camera, sample the composed result, then undo the entire shot.

use layerstack::{EditTarget, Time};
use layerstack_io::{HostStorage, OpenOptions, StageDocument};
use layerstack_schemas::{CannotEdit, usd_geom::Camera};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let options = OpenOptions::default().with_schemas(layerstack_schemas::openusd);
    let mut doc = StageDocument::create(HostStorage::new(), "shot.usda", options)?;
    let target = EditTarget::for_layer(doc.root_layer_id());
    let (camera, report) = doc.edit_schemas(target, |edit| -> Result<_, CannotEdit> {
        let camera = Camera::define(edit, "/Shot/Cam")?;
        camera.set_focal_length_at(edit, 12., 35.);
        Ok(camera)
    })?;

    let path = camera.path();
    let view = Camera::get(&doc.scene(), path).expect("new camera");
    assert_eq!(
        view.focal_length_at(Time::at(12.)),
        Some(35.),
        "the authored focal length at frame 12"
    );
    doc.apply(&report.applied.inverse)?;
    assert!(
        Camera::get(&doc.scene(), path).is_none(),
        "undo removes the camera"
    );
    Ok(())
}
