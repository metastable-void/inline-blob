#![no_std]
#![no_main]
use core::arch::asm;

// The runner supplies a stack and Arm semihosting, with no C runtime or OS calls.
fn host(op: usize, args: &[usize]) -> usize {
    let result: usize;
    unsafe {
        asm!("hlt #0xf000", inout("x0") op => result, in("x1") args.as_ptr(), options(nostack));
    }
    result
}

fn exit(status: usize) -> ! {
    host(0x20, &[0x20026, status]);
    loop {
        core::hint::spin_loop()
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    exit(1)
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let stdout = host(1, &[c":tt".as_ptr() as usize, 4, 3]);
    assert_eq!(&probe::OTHER, b"small");
    for (i, block) in probe::MODEL.chunks_exact(1 << 20).enumerate() {
        assert_eq!(&block[..8], &i.to_le_bytes());
        assert_eq!(block[block.len() - 1], i as u8);
        assert_eq!(host(5, &[stdout, block.as_ptr() as usize, block.len()]), 0);
    }
    exit(0)
}
