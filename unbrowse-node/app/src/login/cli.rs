//! `unbrowse-node sign-in` from a shell, over the sign-in flow it runs.

use crate::{link, login, owner_client, share, store};

/// `sign-in`: links another wallet to this node, on the website with Privy, or with a wallet of their own, through the
/// headless sign-in (`login`), which needs no window. Never needed to join: the node is on the network with its own
/// wallet (spec §86). A linked wallet receives withdrawals, and its deposit can pay for several nodes.
/// - `sign-in` opens the website's sign-in (or, with no browser here, says its address) and waits for it;
/// - `sign-in --wallet <address>` prints the message that wallet signs, and its nonce;
/// - `sign-in --wallet <address> --nonce <nonce> --signature <0x…>` links it with what it signed;
/// - `sign-in --key-file <path>` signs with the wallet key in that file (the owner's alone), here: nothing else needed.
///
/// Then it says what linking does and shows which routes the node will share, which the first listing waits for.
pub(crate) fn sign_in(args: &[String]) -> i32 {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = (|| -> Result<(), String> {
        let way = match a.as_slice() {
            [] => login::Way::Website,
            ["--wallet", owner] => login::Way::Message { owner: owner.to_string() },
            ["--wallet", owner, "--nonce", nonce, "--signature", sig] => login::Way::Signed { owner: owner.to_string(), nonce: nonce.to_string(), signature: sig.to_string() },
            ["--key-file", path] => login::Way::Key(login::key_from_file(std::path::Path::new(path))?),
            _ => return Err("usage: unbrowse-node sign-in [--wallet <address> [--nonce <nonce> --signature <0x…>] | --key-file <path>]".into()),
        };
        let said = &mut |step: login::Step| match step {
            login::Step::Page { url, opened } => {
                println!("sign in with email or Google at {url}");
                if opened {
                    println!("(opened in your browser)");
                }
            }
            login::Step::Waiting => println!("waiting for you to sign in…"),
            login::Step::Asking { owner } => println!("linking {owner}: allow it in the dialog the node opens, or, on a machine with no screen, with `unbrowse-node confirm` on its terminal"),
        };
        match login::sign_in(&owner_client::call_within, way, &login::Waits::default(), said)? {
            login::Done::ToSign { owner, message, nonce } => {
                println!("sign this message with {owner} (as a plain message, personal_sign):\n\n{message}\n");
                println!("then: unbrowse-node sign-in --wallet {owner} --nonce {nonce} --signature <0x…>");
                return Ok(());
            }
            login::Done::Linked { owner } => println!("linked {owner} to this node"),
        }
        println!("{}", link::signed_in_note(store::load_settings().share_routes));
        println!();
        share::cli::show()
    })();
    match done {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}
