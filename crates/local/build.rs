fn main() -> Result<(), adam_agent_fs::BuildError> {
    adam_agent_fs::build("agent").crate_path("::adam_agent_fs").emit()?;
    Ok(())
}
