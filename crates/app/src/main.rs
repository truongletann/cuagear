fn main() {
    let summary = cuagear_core::tray_summary::summarize(&[], 20);
    println!("{}", summary.tooltip);
}
