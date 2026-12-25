fn main() {
    println!("cargo:rerun-if-changed=cuagear.rc");
    println!("cargo:rerun-if-changed=cuagear.manifest");
    let _ = embed_resource::compile("cuagear.rc", embed_resource::NONE);
}
