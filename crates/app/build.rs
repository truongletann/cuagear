fn main() {
    println!("cargo:rerun-if-changed=cuagear.rc");
    println!("cargo:rerun-if-changed=cuagear.manifest");
    println!("cargo:rerun-if-changed=../../assets/logo.ico");
    let _ = embed_resource::compile("cuagear.rc", embed_resource::NONE);
}
