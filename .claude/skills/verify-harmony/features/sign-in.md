# Sign in

With sign-in configured (ADR 0042), every page shows a Sign in form until the user enters the server's username and password. After that, a `harmony_session` cookie opens the library.

## Sub-features

- `sign-in-ok`: correct credentials open the library.
- `sign-in-wrong`: wrong credentials keep the form and show an alert.

## How to get to it (user POV)

- Open any page while signed out. The form replaces the app shell.

## Driving it with playwright-cli

Preconditions: Doctor passes. The session is fresh from `up`, so it is signed out.

- **Wrong password.** Run `P fill 'getByRole("textbox",{name:"Username"})' demo`, `P fill 'getByRole("textbox",{name:"Password"})' wrong` and `P click 'getByRole("button",{name:"Sign in"})'`. The heading `Sign in` stays and an `alert` appears.
- **Right password.** Fill `demo` / `demo` and click `Sign in`. The URL is `/library/albums`, `navigation "Library"` is present, and the `Albums` heading lists `First Light` and `Night Bus`.
- **Proof.** Run `P snapshot --filename=target/verify-harmony/evidence/sign-in/library.aria.yml` and `P screenshot --filename=target/verify-harmony/evidence/sign-in/library.png`.

## Gotchas

- From any Origin other than `:3000`/`:4173` the server answers 403 and the alert reads "the Music Server only accepts changes from its own pages". That is the port, not the password.
- 401s in the console before sign-in are expected.
