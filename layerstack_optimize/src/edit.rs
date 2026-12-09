// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use layerstack::{
    ChangeCursor, EditTarget, LayerId, LayerStore, LiveStage, StoreIdentity, Transaction,
};

pub(crate) fn writable_target(
    live: &LiveStage,
    store: &dyn LayerStore,
    target: LayerId,
) -> Option<EditTarget> {
    EditTarget::for_local_layer(live.stage(), store, target)
        .filter(|_| store.layer(target).is_some() && store.layer_read_only(target).is_none())
}

#[derive(Debug)]
pub(crate) struct GuardedEdit {
    transaction: Transaction,
    cursor: ChangeCursor,
    store: StoreIdentity,
}

impl GuardedEdit {
    pub(crate) fn new(
        live: &mut LiveStage,
        store: &dyn LayerStore,
        target: LayerId,
        mut transaction: Transaction,
    ) -> Self {
        // Guard referenced inputs and all local opinions used to compose them.
        let mut sources = live.stage().used_layers(true);
        sources.insert(target);
        for layer in sources {
            if let Some(source) = store.layer(layer) {
                transaction.expect_generation(layer, source.generation());
            }
        }
        Self {
            transaction,
            cursor: live.change_cursor(),
            store: store.identity(),
        }
    }

    pub(crate) fn transaction_for(
        &self,
        live: &LiveStage,
        store: &dyn LayerStore,
    ) -> Option<&Transaction> {
        (store.identity() == self.store
            && live.revision() == self.cursor.revision()
            && live.changes_since(&mut self.cursor.clone()).is_ok())
        .then_some(&self.transaction)
    }
}
