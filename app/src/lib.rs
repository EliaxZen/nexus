//! O app: telas em `ui/*.slint`, e este código ligando elas ao `nexus-core`.
mod control;
mod keys;
mod platform;
mod sound;
mod view;

slint::include_modules!();

#[cfg(not(target_os = "android"))]
pub fn desktop() {
    use tracing_subscriber::EnvFilter;
    tracing_subscriber::fmt().with_env_filter(EnvFilter::try_from_env("NEXUS_LOG").unwrap_or_else(|_| EnvFilter::new("warn,nexus_core=info,nexus_app=info"))).with_writer(std::io::stderr).init();
    let dir = std::env::var_os("NEXUS_DIR").map(Into::into).unwrap_or_else(|| dirs::data_dir().unwrap_or_else(std::env::temp_dir).join("nexus"));
    let link = std::env::args().nth(1);
    // Já está aberto? Entrega o link para a outra janela e sai.
    let Some(links) = platform::single_instance(&dir, link.as_deref()) else { return };
    run(dir, link, links);
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: slint::android::AndroidApp) {
    use tracing_subscriber::layer::SubscriberExt;
    if let Ok(l) = tracing_android::layer("nexus") {
        let f = tracing_subscriber::EnvFilter::new("error,nexus_core=info,nexus_app=info");
        tracing::subscriber::set_global_default(tracing_subscriber::registry().with(f).with(l)).ok();
    }
    let dir = app.internal_data_path().expect("pasta do app");
    let links = platform::init(&app);
    slint::android::init(app).unwrap();
    run(dir, None, links);
}

fn run(dir: std::path::PathBuf, link: Option<String>, links: std::sync::mpsc::Receiver<String>) {
    use slint::ComponentHandle;
    nexus_core::video::quiet_logs();
    let ui = match MainWindow::new() {
        Ok(u) => u,
        Err(e) => {
            tracing::error!("não abri a janela: {e}");
            return;
        }
    };
    let ctl = control::Control::new(&ui, dir, link, links);
    ui.run().ok();
    ctl.shutdown();
}
