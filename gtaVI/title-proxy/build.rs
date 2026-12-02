fn main() {
    println!("cargo:rustc-link-arg-cdylib=/NODEFAULTLIB");
    println!("cargo:rustc-link-arg-cdylib=/ENTRY:pqpnavi_entry");
}
