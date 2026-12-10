//! Prints the signed-in avatar-fetch reply (read-only).
fn main() {
    let c = rostudio_account::Client::open(rostudio_account::AccountConfig::load().unwrap()).unwrap();
    let (st, t) = c.session.get(&rostudio_account::avatar::avatar_fetch_url(0, c.user_id())).unwrap();
    println!("{st} {t}");
}
