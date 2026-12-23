//! O app: telas em `ui/*.slint`, e este código ligando elas ao `nexus-core`.
mod account;
mod control;
mod keys;
mod people;
mod platform;
mod sound;
mod system;
mod view;

slint::include_modules!();

const LOG: &str = "warn,nexus_core=info,nexus_app=info";

#[cfg(not(target_os = "android"))]
pub fn desktop() {
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::{EnvFilter, Layer};
    let dir: std::path::PathBuf = std::env::var_os("NEXUS_DIR").map(Into::into).unwrap_or_else(|| dirs::data_dir().unwrap_or_else(std::env::temp_dir).join("nexus"));
    let link = std::env::args().nth(1);
    if link.as_deref() == Some(nexus_core::sender::ARG) {
        return nexus_core::sender::child();
    }
    if link.as_deref() == Some("--testar-transmissao") {
        tracing_subscriber::fmt().with_ansi(false).with_writer(std::io::stderr).with_env_filter(EnvFilter::new(LOG)).init();
        let (text, ok) = std::env::current_exe().map_or_else(|e| (e.to_string(), false), |p| nexus_core::capture::check(&p));
        println!("NEXUS {}\n{}\n{text}", nexus_core::VERSION, system::describe());
        std::process::exit(!ok as i32);
    }
    // Já está aberto? Entrega o link para a outra janela e sai.
    let Some(links) = platform::single_instance(&dir, link.as_deref()) else { return };
    // Só depois de saber que esta é a única janela: duas escreveriam no mesmo registro.
    let fall = nexus_core::diag::start(&dir);
    let show = EnvFilter::try_from_env("NEXUS_LOG").unwrap_or_else(|_| EnvFilter::new(LOG));
    let file = tracing_subscriber::fmt::layer().with_ansi(false).with_writer(|| nexus_core::diag::Writer).with_filter(EnvFilter::new(LOG));
    let screen = tracing_subscriber::fmt::layer().with_writer(std::io::stderr).with_filter(show);
    tracing::subscriber::set_global_default(tracing_subscriber::registry().with(file).with(screen)).ok();
    run(dir, link, links, fall);
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: slint::android::AndroidApp) {
    use tracing_subscriber::layer::SubscriberExt;
    let dir = app.internal_data_path().expect("pasta do app");
    let fall = nexus_core::diag::start(&dir);
    let f = tracing_subscriber::EnvFilter::new(LOG);
    let file = tracing_subscriber::fmt::layer().with_ansi(false).with_writer(|| nexus_core::diag::Writer);
    tracing::subscriber::set_global_default(tracing_subscriber::registry().with(f).with(file).with(tracing_android::layer("nexus").ok())).ok();
    let links = platform::init(&app);
    slint::android::init(app).unwrap();
    run(dir, None, links, fall);
}

fn run(dir: std::path::PathBuf, link: Option<String>, links: std::sync::mpsc::Receiver<String>, fall: Option<nexus_core::diag::Fall>) {
    use slint::ComponentHandle;
    nexus_core::video::quiet_logs();
    let fall = platform::last_exit(fall);
    // Perguntar da placa de vídeo pode demorar; a janela não espera.
    std::thread::spawn(|| nexus_core::diag::set_system(system::describe()));
    nexus_core::diag::fall_on_purpose();
    let ui = match MainWindow::new() {
        Ok(u) => u,
        Err(e) => {
            tracing::error!("não abri a janela: {e}");
            return;
        }
    };
    let ctl = control::Control::new(&ui, dir, link, links, fall);
    ui.run().ok();
    ctl.shutdown();
    nexus_core::diag::stop();
}
