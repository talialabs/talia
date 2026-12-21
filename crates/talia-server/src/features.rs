use talia_app::Feature;

/// Every feature crate, one line each. The order is the order of the start
/// hooks within a phase; stop hooks run in reverse.
pub fn features() -> Vec<Box<dyn Feature>> {
    vec![
        Box::new(talia_auth::AuthFeature::default()),
        Box::new(talia_fold::Fold),
        Box::new(talia_log::LogFeature),
        Box::new(talia_settings::Settings),
        Box::new(talia_cmd_message::CmdMessage),
        Box::new(talia_cmd_control::CmdControl),
        Box::new(talia_projects::ProjectsFeature),
        Box::new(talia_shell::ShellFeature),
        Box::new(talia_web::WebFeature::new()),
        Box::new(talia_config::ConfigFeature::new()),
    ]
}
