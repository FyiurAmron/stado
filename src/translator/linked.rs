//! Experimental static registry for DOS process replacement.
use std::collections::BTreeSet;
use std::fmt::Write;
use std::path::{Path, PathBuf};

pub(super) struct Metadata {
    pub file_size: usize,
    pub size: usize,
    pub cs: u16,
    pub ip: u16,
    pub ss: u16,
    pub sp: u16,
}

pub(crate) fn dos_name(path: &Path) -> Result<String, String> {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_uppercase();
    if name.strip_suffix(".EXE").is_some_and(|stem| {
        (1..=8).contains(&stem.len())
            && stem.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
    }) {
        return Ok(name);
    }
    Err(format!(
        "invalid linked DOS name: {} (expected 1-8 letters, digits or underscores and .EXE)",
        path.display()
    ))
}

/// Translate all inputs independently, then define the registry in link order.
/// The first image retains the ordinary symbols and supplies the D: default.
pub fn generate_linked(exe: &Path, joined: &[PathBuf], out: &Path) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    let mut inputs = Vec::new();
    for path in std::iter::once(exe).chain(joined.iter().map(PathBuf::as_path)) {
        let name = dos_name(path)?;
        if !seen.insert(name.clone()) {
            return Err(format!("duplicate linked DOS name: {name}"));
        }
        inputs.push((path, name));
    }
    let mut c = String::from("#include \"linked.h\"\n");
    let mut entries = String::new();
    for (index, (path, name)) in inputs.iter().enumerate() {
        let (dir, prefix) = if index == 0 {
            (out.to_owned(), String::new())
        } else {
            (
                out.join(format!("joined_{index}")),
                format!("image_{index}_"),
            )
        };
        let Metadata {
            file_size,
            size,
            cs,
            ip,
            ss,
            sp,
        } = super::generate_one(path, &dir, &prefix)?;
        writeln!(
            c,
            "extern const uint8_t {prefix}tpc_image[];\nextern void {prefix}tpc_run(void);"
        )
        .unwrap();
        writeln!(entries, "    {{\"C:\\\\{name}\", {file_size}, {prefix}tpc_image, {size}, {cs}, {ip}, {ss}, {sp}, {prefix}tpc_run}},").unwrap();
    }
    writeln!(c, "const struct dos_image dos_images[] = {{\n{entries}}};").unwrap();
    c.push_str("const size_t dos_image_count = sizeof dos_images / sizeof dos_images[0];\n");
    std::fs::write(out.join("registry.c"), c).map_err(|e| format!("registry.c: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_validated_before_translation() {
        assert_eq!(dos_name(Path::new("dir/a_b1.exe")).unwrap(), "A_B1.EXE");
        for bad in [".EXE", "123456789.EXE", "A.B.EXE", "A.COM", "A\".EXE"] {
            assert!(dos_name(Path::new(bad)).is_err());
        }
        let err =
            generate_linked(Path::new("A.EXE"), &["dir/a.exe".into()], Path::new(".")).unwrap_err();
        assert!(err.contains("duplicate linked DOS name"));
    }
}
