//! Prints the map of a project as `codaris look` shows it: `map <project>`.

fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let root = std::env::args().nth(1).ok_or("usage: map <project>")?;
    print!(
        "{}",
        codaris_index::project_map(root.as_ref(), "project", "")?
    );
    Ok(())
}
