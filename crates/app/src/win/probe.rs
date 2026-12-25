use super::{audio, bluetooth, hid};

pub fn run_probe() -> Result<(), String> {
    print!("{}", hid::probe_raw_hid());

    println!("\n=== Bluetooth ===");
    match bluetooth::radio_enabled() {
        Ok(on) => println!("  Radio: {}", if on { "ON" } else { "OFF" }),
        Err(e) => println!("  Radio error: {e}"),
    }
    for dev in bluetooth::list_paired_devices() {
        println!(
            "  {} (addr={:012X}, connected={}, bat={:?})",
            dev.name, dev.address, dev.connected, dev.battery_pct
        );
    }

    println!("\n=== Audio Endpoints ===");
    match audio::list_endpoints() {
        Ok(eps) => {
            for ep in eps {
                let kind = if ep.is_input { "IN " } else { "OUT" };
                let def = if ep.is_default { "*" } else { " " };
                let comm = if ep.is_default_comm { "C" } else { " " };
                let hfp = if ep.is_hands_free { " [HFP]" } else { "" };
                println!("  [{kind}] {def}{comm} {}{hfp}", ep.name);
            }
        }
        Err(e) => println!("  Audio error: {e}"),
    }
    Ok(())
}
