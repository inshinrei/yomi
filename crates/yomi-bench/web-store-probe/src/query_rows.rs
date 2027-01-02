use yomi_storage::StoragePort;

pub(crate) struct StoreRows<'a>(pub(crate) &'a dyn yomi_storage::StoreRead);

impl yomi_query::QueryRows for StoreRows<'_> {
    fn entity_bytes(
        &self,
        key: yomi_id::EntityKey,
    ) -> Result<Option<Vec<u8>>, yomi_storage::StorageError> {
        self.0.entity_bytes(key.kind.0, key.local_raw)
    }

    fn entity_rev(
        &self,
        key: yomi_id::EntityKey,
    ) -> Result<Option<u64>, yomi_storage::StorageError> {
        self.0.entity_rev(key.kind.0, key.local_raw)
    }

    fn list_entities(
        &self,
        kind: yomi_id::EntityKind,
        parent: Option<yomi_id::EntityKey>,
        limit: u32,
    ) -> Result<Vec<yomi_query::ListedRow>, yomi_storage::StorageError> {
        yomi_query::QueryRows::list_entities(self.0, kind, parent, limit)
    }

    fn entity_row_into(
        &self,
        key: yomi_id::EntityKey,
        out: &mut Vec<u8>,
    ) -> Result<Option<u64>, yomi_storage::StorageError> {
        self.0.entity_row_into(key.kind.0, key.local_raw, out)
    }

    fn visit_entities(
        &self,
        kind: yomi_id::EntityKind,
        parent: Option<yomi_id::EntityKey>,
        limit: u32,
        visit: &mut dyn FnMut(u64, u64, &[u8]),
    ) -> Result<(), yomi_storage::StorageError> {
        let parent = parent.map(|key| (key.kind.0, key.local_raw));
        self.0.visit_entities(kind.0, parent, limit, visit)
    }

    fn visit_stamps(
        &self,
        kind: yomi_id::EntityKind,
        parent: Option<yomi_id::EntityKey>,
        limit: u32,
        visit: &mut dyn FnMut(u64, u64),
    ) -> Result<(), yomi_storage::StorageError> {
        let parent = parent.map(|key| (key.kind.0, key.local_raw));
        self.0.visit_stamps(kind.0, parent, limit, visit)
    }

    fn entity_order(
        &self,
        key: yomi_id::EntityKey,
    ) -> Result<Option<(u64, u64)>, yomi_storage::StorageError> {
        self.0.entity_order(key.kind.0, key.local_raw)
    }

    fn visit_page_stamps(
        &self,
        kind: yomi_id::EntityKind,
        parent: Option<yomi_id::EntityKey>,
        scan: yomi_storage::PageScan,
        limit: u32,
        visit: &mut dyn FnMut(u64, u64, u64),
    ) -> Result<(), yomi_storage::StorageError> {
        let parent = parent.map(|key| (key.kind.0, key.local_raw));
        self.0.visit_page_stamps(kind.0, parent, scan, limit, visit)
    }

    fn entity_parent(
        &self,
        key: yomi_id::EntityKey,
    ) -> Result<Option<yomi_id::EntityKey>, yomi_storage::StorageError> {
        Ok(self
            .0
            .entity_parent(key.kind.0, key.local_raw)?
            .map(|(kind, local)| yomi_id::EntityKey {
                kind: yomi_id::EntityKind(kind),
                local_raw: local,
            }))
    }
}

pub(crate) fn drain_web(
    store: &yomi_web::WebStore,
    engine: &mut yomi_query::QueryEngine,
) -> Result<Vec<yomi_query::QueryId>, String> {
    let mut deltas = Vec::new();
    store
        .read_tx(|rx| {
            engine.drain_deltas(&StoreRows(rx), &mut deltas)?;
            Ok(())
        })
        .map_err(|err| format!("fail web parent drain {err:?}"))?;
    Ok(deltas.into_iter().map(|delta| delta.query_id).collect())
}
