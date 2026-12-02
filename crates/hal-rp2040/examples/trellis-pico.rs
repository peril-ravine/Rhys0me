//! Trellis OS — Raspberry Pi Pico firmware (RP2040, thumbv6m-none-eabi).
//!
//! M5 scope: same kernel + resource registry as QEMU, on real hardware.
//! Board manifest = first catalog entry: UART0 (GP0/GP1) and LED (GP25)
//! registered as Device resources.
//!
//! Build:  cargo build -p hal-rp2040 --example trellis-pico --target thumbv6m-none-eabi
//! Flash:  picotool load -v target/thumbv6m-none-eabi/debug/examples/trellis-pico
//!         (or probe-rs run)
//!
//! Real-content cfg is `arm`+`none`; on host this compiles to a stub so
//! workspace builds stay green.

#![cfg_attr(all(target_arch = "arm", target_os = "none"), no_std)]
#![cfg_attr(all(target_arch = "arm", target_os = "none"), no_main)]

#[cfg(all(target_arch = "arm", target_os = "none"))]
mod firmware {
    use embedded_hal::digital::OutputPin;
    use hal::clocks::init_clocks_and_plls;
    use hal::fugit::RateExtU32;
    use hal::gpio::Pins;
    use hal::pac;
    use hal::sio::Sio;
    use hal::uart::{
        DataBits, Enabled, StopBits, UartConfig, UartDevice, UartPeripheral, ValidUartPinout,
    };
    use hal::watchdog::Watchdog;
    use hal::Clock;
    use panic_halt as _;
    use resource_core::{
        Capability, CapabilitySet, PresenceState, ResourceId, ResourceType, TrustLevel,
    };
    use rp2040_hal as hal;
    use trellis_kernel::log::Level;
    use trellis_kernel::{Kernel, Output};

    /// 12 MHz crystal on the Pico board.
    const XOSC_CRYSTAL_FREQ: u32 = 12_000_000;

    /// Second-stage bootloader — must sit at flash offset 0.
    /// W25Q080 = the flash part on Raspberry Pi Pico.
    #[link_section = ".boot2"]
    #[used]
    static BOOT2: [u8; 256] = rp2040_boot2::BOOT_LOADER_W25Q080;

    /// UART0 as the kernel's console output. Generic over device/pinout —
    /// the `Enabled` state is what `write_full_blocking` requires.
    struct UartConsole<D, P>(UartPeripheral<Enabled, D, P>)
    where
        D: UartDevice,
        P: ValidUartPinout<D>;

    impl<D, P> Output for UartConsole<D, P>
    where
        D: UartDevice,
        P: ValidUartPinout<D>,
    {
        fn write_str(&mut self, s: &str) {
            // write_full_blocking handles partial writes; errors are
            // impossible to report through Output — a dead UART shows up
            // as a stuck console, which is honest for Phase 0.
            self.0.write_full_blocking(s.as_bytes());
        }
    }

    #[hal::entry]
    fn main() -> ! {
        let mut peripherals = match pac::Peripherals::take() {
            Some(p) => p,
            None => hal::halt(),
        };
        let sio = Sio::new(peripherals.SIO);
        let pins = Pins::new(
            peripherals.IO_BANK0,
            peripherals.PADS_BANK0,
            sio.gpio_bank0,
            &mut peripherals.RESETS,
        );
        let mut watchdog = Watchdog::new(peripherals.WATCHDOG);
        let clocks = match init_clocks_and_plls(
            XOSC_CRYSTAL_FREQ,
            peripherals.XOSC,
            peripherals.CLOCKS,
            peripherals.PLL_SYS,
            peripherals.PLL_USB,
            &mut peripherals.RESETS,
            &mut watchdog,
        ) {
            Ok(c) => c,
            Err(_) => hal::halt(),
        };

        // UART0 on GP0 (TX) / GP1 (RX) — Pico header pins 1/2.
        let uart_pins = (pins.gpio0.into_function(), pins.gpio1.into_function());
        let uart = match UartPeripheral::new(peripherals.UART0, uart_pins, &mut peripherals.RESETS)
            .enable(
                UartConfig::new(115200.Hz(), DataBits::Eight, None, StopBits::One),
                clocks.peripheral_clock.freq(),
            ) {
            Ok(u) => u,
            Err(_) => hal::halt(),
        };

        // LED on GP25 (Pico's onboard LED).
        let mut led = pins.gpio25.into_push_pull_output();

        let mut console = UartConsole(uart);
        let mut kernel = Kernel::new(&mut console);
        kernel.log(Level::Info, "Trellis OS — Zen Zero");
        kernel.log(Level::Info, "Phase 0 RP2040 bring-up (Pico)");
        kernel.log(Level::Info, "resource registry online");

        // Board manifest — first catalog entry: hardware present at
        // fixed addresses, declared with capabilities + trust.
        let rw = CapabilitySet::EMPTY
            .with(Capability::Read)
            .with(Capability::Write);
        let uart_id = match kernel.register(
            ResourceType::Device,
            rw,
            TrustLevel::Nominal,
            PresenceState::Present,
            ResourceId::INVALID,
        ) {
            Ok(id) => id,
            Err(_) => halt(&mut kernel, "fatal: uart resource registration failed"),
        };
        let led_id = match kernel.register(
            ResourceType::Device,
            CapabilitySet::EMPTY.with(Capability::Write),
            TrustLevel::Nominal,
            PresenceState::Present,
            ResourceId::INVALID,
        ) {
            Ok(id) => id,
            Err(_) => halt(&mut kernel, "fatal: led resource registration failed"),
        };
        kernel.log(Level::Info, "board manifest: uart0 + led registered");

        // Client actor + grant demo, same shape as QEMU.
        let client = match kernel.register(
            ResourceType::Application,
            CapabilitySet::EMPTY,
            TrustLevel::Nominal,
            PresenceState::Present,
            ResourceId::INVALID,
        ) {
            Ok(id) => id,
            Err(_) => halt(&mut kernel, "fatal: client registration failed"),
        };

        let _ = kernel.authorize(client, uart_id, Capability::Write);
        if kernel
            .grant(ResourceId::INVALID, client, uart_id, rw)
            .is_err()
        {
            halt(&mut kernel, "fatal: grant failed");
        }
        kernel.log(Level::Info, "grant recorded: client -> uart0 rw");

        // LED heartbeat: toggle a few times so the resource is visibly
        // exercised on hardware.
        for i in 0..3 {
            let _ = led.set_high();
            busy_delay();
            let _ = led.set_low();
            busy_delay();
            kernel.log(
                Level::Info,
                match i {
                    0 => "led heartbeat 1/3",
                    1 => "led heartbeat 2/3",
                    _ => "led heartbeat 3/3",
                },
            );
        }

        kernel.log(Level::Info, "kernel idle — registry holds uart0 + led");
        let _ = (uart_id, led_id); // ids logged via registry; kept for M6
        loop {
            cortex_m::asm::wfi();
        }
    }

    /// Crude busy delay — no Timer plumbing needed for a heartbeat demo.
    fn busy_delay() {
        for _ in 0..2_000_000 {
            cortex_m::asm::nop();
        }
    }

    fn halt(kernel: &mut Kernel<'_>, msg: &str) -> ! {
        kernel.log(Level::Error, msg);
        loop {
            cortex_m::asm::wfi();
        }
    }
}

#[cfg(not(all(target_arch = "arm", target_os = "none")))]
fn main() {
    println!("trellis-pico firmware is for thumbv6m-none-eabi (RP2040); nothing to run here.");
}
