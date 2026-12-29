use anyhow::anyhow;
use collomatique_rpc::{AppProtocol, InitMsg};

pub fn send_exit() {
    // The last thing this process does, so there is nothing left to abandon if
    // it fails; the host learns the same thing from the channel closing.
    if let Err(e) = collomatique_rpc::send_graceful_exit() {
        eprintln!("Erreur à l'envoi du message de sortie : {e}");
    }
}

/// Main RPC Engine function
///
/// Runs the RPC engine on the channel named in the environment by whoever
/// spawned it, forwarding the initial application message to `app_handler`.
///
/// A channel carries one job from start to finish, so `app_handler` is called
/// once and takes ownership of what it is given.
pub fn run_engine<P, F>(app_handler: F) -> Result<(), anyhow::Error>
where
    P: AppProtocol,
    F: FnOnce(P::Init) -> Result<(), anyhow::Error>,
{
    // Insurance for the Unix subprocess-teardown mechanism: children die when their
    // parent dies because closing the parent-held pty master hangs up the child's
    // controlling terminal, delivering SIGHUP (default disposition: terminate). Reset
    // SIGHUP to SIG_DFL up front so that a signal handler installed by a linked C
    // library or embedded Python interpreter can never leave a worker alive through
    // the hangup.
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGHUP, libc::SIG_DFL);
    }

    // Before anything else: the protocol lives on its own channel, and nothing
    // below can say a word until this process has joined it. stdout and stderr
    // stay what they look like — output for whoever is watching.
    collomatique_rpc::connect_channel()
        .map_err(|e| anyhow!("Impossible de rejoindre le canal RPC : {e}"))?;

    eprintln!("Waiting for initial payload...");
    // Covers the whole wait plus the decode: the parent may not have finished
    // writing yet, so this is an upper bound on the channel's own cost, not a
    // measurement of deserialization alone.
    let t_payload = std::time::Instant::now();
    let init_msg = collomatique_rpc::receive_init::<P>()
        .map_err(|e| anyhow!("Unknown initial payload: {}", e))?;
    eprintln!("Payload received! ({:.2?})", t_payload.elapsed());

    let InitMsg::App(app) = init_msg;
    app_handler(app)?;

    eprintln!("Exiting...");
    send_exit();

    Ok(())
}
