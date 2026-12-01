//! Acknowledge, transfer and retrieve data through the Cloud Files API.
use crate::group::clipboard_files::windows::cloud::STATUS_OK;
use crate::group::clipboard_files::windows::cloud::callbacks::Request;
use crate::group::clipboard_files::windows::cloud::state::State;
use anyhow::{Result, ensure};
use std::mem::{offset_of, size_of};
use windows::Win32::Foundation::NTSTATUS;
use windows::Win32::Storage::CloudFilters::{
    CF_OPERATION_PARAMETERS, CF_OPERATION_PARAMETERS_0, CF_OPERATION_PARAMETERS_0_0,
    CF_OPERATION_PARAMETERS_0_1, CF_OPERATION_PARAMETERS_0_2, CF_OPERATION_PARAMETERS_0_6,
    CF_OPERATION_PARAMETERS_0_7, CF_OPERATION_TYPE, CF_OPERATION_TYPE_ACK_DATA,
    CF_OPERATION_TYPE_ACK_RENAME, CF_OPERATION_TYPE_RETRIEVE_DATA, CF_OPERATION_TYPE_TRANSFER_DATA,
};

impl State {
    pub(super) fn ack_data(
        &self,
        request: &Request,
        offset: u64,
        length: u64,
        status: NTSTATUS,
    ) -> Result<()> {
        let info = request.operation(self, CF_OPERATION_TYPE_ACK_DATA);
        let mut args = CF_OPERATION_PARAMETERS {
            ParamSize: (offset_of!(CF_OPERATION_PARAMETERS, Anonymous)
                + size_of::<CF_OPERATION_PARAMETERS_0_2>()) as u32,
            Anonymous: CF_OPERATION_PARAMETERS_0 {
                AckData: CF_OPERATION_PARAMETERS_0_2 {
                    CompletionStatus: status,
                    Offset: offset as i64,
                    Length: length as i64,
                    ..Default::default()
                },
            },
        };
        // SAFETY: `info` carries this request's connection, transfer and request
        // keys and `args` is a live `CF_OPERATION_PARAMETERS` whose `ParamSize`
        // matches the `AckData` arm it selects, so the call reads exactly the fields
        // it sets.
        unsafe { self.api.execute(&info, &mut args) }
    }
    pub(super) fn fail_data(&self, request: &Request, status: NTSTATUS) -> Result<()> {
        let info = request.operation(self, CF_OPERATION_TYPE_TRANSFER_DATA);
        let mut args = CF_OPERATION_PARAMETERS {
            ParamSize: (offset_of!(CF_OPERATION_PARAMETERS, Anonymous)
                + size_of::<CF_OPERATION_PARAMETERS_0_0>()) as u32,
            Anonymous: CF_OPERATION_PARAMETERS_0 {
                TransferData: CF_OPERATION_PARAMETERS_0_0 {
                    CompletionStatus: status,
                    Offset: 0,
                    Length: self.file_size(request.index).unwrap_or(0) as i64,
                    ..Default::default()
                },
            },
        };
        // SAFETY: `info` carries this request's connection, transfer and request
        // keys and `args` is a live `CF_OPERATION_PARAMETERS` whose `ParamSize`
        // matches the `TransferData` arm it selects, so the call reads exactly the
        // fields it sets.
        unsafe { self.api.execute(&info, &mut args) }
    }
    pub(super) fn ack_action(
        &self,
        request: &Request,
        kind: CF_OPERATION_TYPE,
        status: NTSTATUS,
    ) -> Result<()> {
        let info = request.operation(self, kind);
        let mut args = if kind == CF_OPERATION_TYPE_ACK_RENAME {
            CF_OPERATION_PARAMETERS {
                ParamSize: (offset_of!(CF_OPERATION_PARAMETERS, Anonymous)
                    + size_of::<CF_OPERATION_PARAMETERS_0_6>()) as u32,
                Anonymous: CF_OPERATION_PARAMETERS_0 {
                    AckRename: CF_OPERATION_PARAMETERS_0_6 {
                        CompletionStatus: status,
                        ..Default::default()
                    },
                },
            }
        } else {
            CF_OPERATION_PARAMETERS {
                ParamSize: (offset_of!(CF_OPERATION_PARAMETERS, Anonymous)
                    + size_of::<CF_OPERATION_PARAMETERS_0_7>()) as u32,
                Anonymous: CF_OPERATION_PARAMETERS_0 {
                    AckDelete: CF_OPERATION_PARAMETERS_0_7 {
                        CompletionStatus: status,
                        ..Default::default()
                    },
                },
            }
        };
        // SAFETY: `info` carries this request's connection, transfer and request
        // keys and `args` is a live `CF_OPERATION_PARAMETERS` whose `ParamSize`
        // matches the `AckRename` or `AckDelete` arm it selects, so the call reads
        // exactly the fields it sets.
        unsafe { self.api.execute(&info, &mut args) }
    }
    pub(super) fn transfer(&self, request: &Request, offset: u64, data: &[u8]) -> Result<()> {
        let info = request.operation(self, CF_OPERATION_TYPE_TRANSFER_DATA);
        let mut args = CF_OPERATION_PARAMETERS {
            ParamSize: (offset_of!(CF_OPERATION_PARAMETERS, Anonymous)
                + size_of::<CF_OPERATION_PARAMETERS_0_0>()) as u32,
            Anonymous: CF_OPERATION_PARAMETERS_0 {
                TransferData: CF_OPERATION_PARAMETERS_0_0 {
                    CompletionStatus: STATUS_OK,
                    Buffer: data.as_ptr().cast(),
                    Offset: offset as i64,
                    Length: data.len() as i64,
                    ..Default::default()
                },
            },
        };
        // SAFETY: `info` carries this request's connection, transfer and request
        // keys and `args` selects the `TransferData` arm whose `Buffer` points at the
        // live `data` slice of exactly `data.len()` bytes, so the call reads only the
        // bytes it is given.
        unsafe { self.api.execute(&info, &mut args) }
    }
    pub(super) fn retrieve(&self, request: &Request, offset: u64, data: &mut [u8]) -> Result<()> {
        let info = request.operation(self, CF_OPERATION_TYPE_RETRIEVE_DATA);
        let mut args = CF_OPERATION_PARAMETERS {
            ParamSize: (offset_of!(CF_OPERATION_PARAMETERS, Anonymous)
                + size_of::<CF_OPERATION_PARAMETERS_0_1>()) as u32,
            Anonymous: CF_OPERATION_PARAMETERS_0 {
                RetrieveData: CF_OPERATION_PARAMETERS_0_1 {
                    Buffer: data.as_mut_ptr().cast(),
                    Offset: offset as i64,
                    Length: data.len() as i64,
                    ..Default::default()
                },
            },
        };
        // SAFETY: `info` carries this request's connection, transfer and request
        // keys and `args` selects the `RetrieveData` arm whose `Buffer` points at the
        // live, writable `data` slice of exactly `data.len()` bytes, so the call writes
        // at most that many bytes into it.
        unsafe { self.api.execute(&info, &mut args) }?;
        ensure!(
            // SAFETY: `args` is the live parameter block the `RetrieveData` call above
            // filled in, and that arm stores `ReturnedLength`, so the field read here is
            // the one the call wrote.
            unsafe { args.Anonymous.RetrieveData.ReturnedLength } == data.len() as i64,
            "The native file cache returned an incomplete range"
        );
        Ok(())
    }
}
