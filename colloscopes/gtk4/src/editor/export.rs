pub fn export_to_xlsx(
    params: &collomatique_state_colloscopes::colloscope_params::Parameters,
    colloscope: &collomatique_state_colloscopes::colloscopes::Colloscope,
    path: &std::path::Path,
    xlsx_config: &collomatique_xlsx::Config,
) -> Result<(), anyhow::Error> {
    collomatique_xlsx::write_xlsx(params, colloscope, path, xlsx_config)
        .map_err(|e| anyhow::anyhow!("Failed to write XLSX: {e}"))?;
    Ok(())
}
