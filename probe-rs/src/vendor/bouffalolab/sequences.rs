//! BL70x debug sequence.

use std::{sync::Arc, time::Duration};

use crate::{Error, MemoryInterface};

use crate::architecture::riscv::{
    communication_interface::RiscvCommunicationInterface, sequences::RiscvDebugSequence,
};

#[derive(Debug)]
pub(super) struct Bl70x;

impl Bl70x {
    pub(super) fn create() -> Arc<dyn RiscvDebugSequence> {
        Arc::new(Self)
    }
}

impl RiscvDebugSequence for Bl70x {
    fn reset_system_and_halt(
        &self,
        interface: &mut RiscvCommunicationInterface,
        timeout: Duration,
    ) -> Result<(), Error> {
        const PARK: u64 = 0x2201_fff0;
        const RSV0: u64 = 0x4000_f100;
        const RSV1: u64 = 0x4000_f104;
        interface.halt(timeout)?;
        let saved = [
            interface.read_word_32(PARK)?,
            interface.read_word_32(RSV0)?,
            interface.read_word_32(RSV1)?,
        ];
        // The ROM wake-up path parks in a temporary RAM loop before stock
        // firmware can initialize peripherals. Preserve the borrowed RAM word.
        let result = (|| {
            interface.write_word_32(PARK, 0x0000_006f)?; // jal zero, 0
            interface.write_word_32(RSV1, PARK as u32)?;
            interface.write_word_32(RSV0, 0x4e42_4845)?;

            // GLB_SW_System_Reset: select RC32M before latching undivided HCLK/BCLK.
            let root = interface.read_word_32(0x4000_f030)?;
            interface.write_word_32(0x4000_f030, root & !3)?;
            let clocks = interface.read_word_32(0x4000_0000)?;
            interface.write_word_32(0x4000_0000, clocks & 0xff00_00ff)?;
            interface.write_word_32(0x4000_0ffc, 1)?;
            interface.write_word_32(0x4000_0ffc, 0)?;
            let resets = interface.read_word_32(0x4000_0018)? & !7;
            interface.write_word_32(0x4000_0018, resets)?;
            // Reset can interrupt the program-buffer store's completion handshake.
            let reset_result = interface.write_word_32(0x4000_0018, resets | 6);
            std::thread::sleep(Duration::from_millis(2));
            interface.enter_debug_mode()?;
            interface.halt(timeout)?;
            let pc = interface.read_csr_progbuf(0x7b1)?;
            let wakeup = interface.read_word_32(RSV0)?;
            if pc != PARK || wakeup != 0x4e42_4857 {
                return Err(Error::Other(format!(
                    "BL70x system reset did not reach the ROM parking loop: PC={pc:#x}, wakeup={wakeup:#x}, reset={reset_result:?}"
                )));
            }
            interface.write_word_32(PARK, saved[0])?;
            interface.write_word_32(RSV0, saved[1])?;
            interface.write_word_32(RSV1, saved[2])?;
            let dcsr = interface.read_csr_progbuf(0x7b0)?;
            interface.write_csr(0x7b0, dcsr | (1 << 15))?;
            let mstatus = interface.read_csr_progbuf(0x300)?;
            interface.write_csr(0x300, mstatus & !8)?;
            // Resume at the ROM entry.
            interface.write_csr(0x7b1, 0x2100_0000)?;
            Ok(())
        })();
        if result.is_err() && interface.halt(timeout).is_ok() {
            // Do not leave a stale ROM wake-up request after a failed reset.
            let _ = interface.write_word_32(PARK, saved[0]);
            let _ = interface.write_word_32(RSV0, saved[1]);
            let _ = interface.write_word_32(RSV1, saved[2]);
        }
        result
    }
}
