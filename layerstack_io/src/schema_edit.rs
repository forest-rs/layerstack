// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Typed reads and one-transaction edits at the document boundary.

use crate::{ApplyError, ApplyReport, StageDocument, Storage};
use core::fmt;
use layerstack::EditTarget;
use layerstack_schemas::{Scene, SchemaEdit};

/// Why [`StageDocument::edit_schemas`] failed.
#[derive(Debug)]
pub enum SchemaEditError<E> {
    /// The closure declined the transaction. No edits were applied.
    Author(E),
    /// Target validation, transaction application or asset loading failed.
    /// [`ApplyError::Load`] includes the inverse of the applied edit.
    Apply(ApplyError),
}

impl<E: fmt::Display> fmt::Display for SchemaEditError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Author(error) => error.fmt(f),
            Self::Apply(error) => error.fmt(f),
        }
    }
}

impl<E: core::error::Error + 'static> core::error::Error for SchemaEditError<E> {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        Some(match self {
            Self::Author(error) => error,
            Self::Apply(error) => error,
        })
    }
}

impl<B: Storage> StageDocument<B> {
    /// Borrow the current stage and its store together for typed schema reads.
    #[must_use]
    pub fn scene(&self) -> Scene<'_> {
        Scene::new(self.stage().stage(), self.store())
    }

    /// Author through one explicit target, then [apply](Self::apply) once.
    /// Returns the closure's value and the report, including the inverse
    /// transaction and any asset loads. Saving is a separate operation.
    ///
    /// ```
    /// use layerstack::EditTarget;
    /// use layerstack_io::{HostStorage, OpenOptions, StageDocument};
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut doc = StageDocument::create(HostStorage::new(), "shot.usda", OpenOptions::default())?;
    /// let target = EditTarget::for_layer(doc.root_layer_id());
    /// let (shot, report) = doc.edit_schemas(target, |edit| edit.define_prim("/Shot", "Xform"))?;
    /// assert!(doc.scene().stage().prim(shot.path(), doc.store()).is_some());
    /// doc.apply(&report.applied.inverse)?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// A stale or foreign bound target fails before the closure runs. Returning an error
    /// discards the pending transaction. As with [`Self::apply`], a load
    /// failure after application retains the edit and reports its inverse.
    pub fn edit_schemas<T, E>(
        &mut self,
        target: EditTarget,
        author: impl FnOnce(&mut SchemaEdit<'_>) -> Result<T, E>,
    ) -> Result<(T, ApplyReport), SchemaEditError<E>> {
        let (store, live) = self.parts_mut();
        let mut edit = SchemaEdit::new(live.stage(), store, target)
            .map_err(|error| SchemaEditError::Apply(error.into()))?;
        let result = author(&mut edit).map_err(SchemaEditError::Author)?;
        let transaction = edit.finish();
        let report = self.apply(&transaction).map_err(SchemaEditError::Apply)?;
        Ok((result, report))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HostStorage, OpenOptions};

    #[test]
    fn closure_failure_discards_pending_writes_and_invalid_target_skips_authoring() {
        let mut doc =
            StageDocument::create(HostStorage::new(), "scene.usda", OpenOptions::default())
                .unwrap();
        let target = EditTarget::for_layer(doc.root_layer_id());
        let result = doc.edit_schemas(target, |edit| {
            edit.define_prim("/Pending", "Xform")?;
            edit.define_prim("relative", "Xform")
        });
        assert!(matches!(result, Err(SchemaEditError::Author(_))));
        assert!(doc.view().prim("/Pending").is_none());

        let other = StageDocument::create(HostStorage::new(), "other.usda", OpenOptions::default())
            .unwrap();
        let view = other.view();
        let foreign = view
            .edit_target_for_layer(&view.root_layer().unwrap())
            .unwrap();
        let result = doc.edit_schemas::<(), ()>(foreign, |_| panic!("invalid target"));
        assert!(matches!(
            result,
            Err(SchemaEditError::Apply(ApplyError::Edit(_)))
        ));
    }
}
