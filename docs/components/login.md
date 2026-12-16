# Login

*Dialogs and screens · from ctm-widgets*

A passphrase typed hidden; locked out after wrong tries, counting down;
a logout confirm with a countdown. With the `passphrase` feature,
`Passphrase` keeps the passphrase as an Argon2 hash.

![a login](../img/ctm/widget-login.svg)

![locked out after wrong tries](../img/ctm/widget-lockout.svg)

![a logout confirm counting down](../img/ctm/widget-logout.svg)

## Usage

```rust
let kept = Passphrase::new("open sesame")?;
let check = move |user: &str, secret: &str| user == "ada" && kept.verify(secret);
LoginWidget::new(Login::new("Login"), check, theme)
```

```rust
LogoutWidget::new(
    Logout::new("ada")
        .with_message("Your panes keep running; log in again to see them.")
        .after(Duration::from_secs(60), now),
    theme,
)
```

## Keys

```{include} ../crates/keys/widget-login.md
```
