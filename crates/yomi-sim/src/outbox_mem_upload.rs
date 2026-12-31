use yomi_storage::{StorageError, UploadInsert, UploadRow};

use super::outbox_mem::MemOutbox;

impl MemOutbox {
    pub(crate) fn mem_insert_upload(
        &mut self,
        row: &UploadInsert<'_>,
    ) -> Result<u64, StorageError> {
        row.sqlite_ready()?;
        if self.uploads.len() >= yomi_storage::UPLOAD_JOB_CAP {
            return Err(StorageError::Constraint);
        }
        self.next_upload = self.next_upload.saturating_add(1);
        let upload_id = self.next_upload;
        self.uploads.push(UploadRow {
            upload_id,
            parent_kind: row.parent_kind,
            parent_local: row.parent_local,
            blob: row.blob,
            total_bytes: row.total_bytes,
            chunk_bytes: row.chunk_bytes,
            acked_offset: 0,
            upload_url: None,
            create_url: row.create_url.to_string(),
            created_at_ms: row.now_ms,
        });
        Ok(upload_id)
    }

    pub(crate) fn mem_upload_row(&self, upload_id: u64) -> Result<Option<UploadRow>, StorageError> {
        Ok(self
            .uploads
            .iter()
            .find(|row| row.upload_id == upload_id)
            .cloned())
    }

    pub(crate) fn mem_active_uploads(&self) -> Vec<UploadRow> {
        let mut rows = self.uploads.clone();
        rows.sort_by_key(|row| (row.created_at_ms, row.upload_id));
        rows
    }

    pub(crate) fn mem_ack_upload(
        &mut self,
        upload_id: u64,
        acked_offset: u64,
        upload_url: Option<&str>,
    ) -> Result<(), StorageError> {
        let Some(row) = self
            .uploads
            .iter_mut()
            .find(|row| row.upload_id == upload_id)
        else {
            return Err(StorageError::Constraint);
        };
        yomi_storage::offset_ok(acked_offset, row.total_bytes)?;
        if let Some(url) = upload_url {
            yomi_storage::url_ok(url)?;
            row.upload_url = Some(url.to_string());
        }
        row.acked_offset = acked_offset;
        Ok(())
    }

    pub(crate) fn mem_delete_upload(
        &mut self,
        upload_id: u64,
    ) -> Result<Option<UploadRow>, StorageError> {
        let Some(index) = self
            .uploads
            .iter()
            .position(|row| row.upload_id == upload_id)
        else {
            return Ok(None);
        };
        Ok(Some(self.uploads.remove(index)))
    }

    pub(crate) fn mem_upload_held(&self, parent_kind: u16, parent_local: u64) -> bool {
        self.uploads
            .iter()
            .any(|row| row.parent_kind == parent_kind && row.parent_local == parent_local)
    }
}
