# MuIsland email verification

The custom confirmation page lives at `demo/auth/` and is published with the existing GitHub Pages workflow. Production action URL:

`https://muhameho.github.io/Muisland/auth/`

## Live activation status (2026-12-13)

The page is published on GitHub Pages and its tests passed. Attempting to save sender/subject changes in the actual Firebase project produced this console restriction: **“Email template updates are currently unavailable for this project.”** Firebase directs the project owner to Support. The save was rejected: the live sender remains `noreply@muisland-3ddb8.firebaseapp.com`, its sender name is unset, and the original subject and action URL remain in place. The new page is **not yet used by verification emails**. The settings below are the reviewed intended configuration, not claims of an applied deployment. The [support request](SUPPORT-EMAIL-TEMPLATES.md) was submitted with the user's approval on 2026-12-13, and the official form confirmed **Request Sent**. Activation remains blocked pending Firebase's response.

Firebase Console → Authentication → Templates → Email address verification:

- Sender name: **MuIsland**
- Sender local part: **verify** (keep the Firebase-provided domain until an owned domain is available)
- English subject: **Confirm your email · MuIsland**
- Arabic subject: **تأكيد بريدك الإلكتروني · MuIsland**
- Customize action URL: the production URL above, after its deployment is confirmed.
- Leave reply-to blank unless a monitored support mailbox is available.

Firebase's standard verification-email message body is read-only in this project's console. The HTML templates in `email-templates/` are drafts for a future custom delivery backend; they are **not** active Firebase templates. Do not claim they were deployed just because these files are committed. Full branded HTML delivery requires server-side generation of Firebase verification links with the Admin SDK plus an authorized SMTP/email provider. Never place SMTP secrets or an Admin credential in the desktop clients or this static page.

## Page behavior

- Directly verifies only `mode=verifyEmail` and this project's public API key. Because Firebase applies the custom URL across templates, known non-verification actions offer an explicit continuation to the fixed official project handler; arbitrary continuation destinations are never followed.
- Sends the one-time code only to the fixed Firebase endpoint, after the user presses Confirm.
- Removes action-code query parameters from subsequent browser history/referrers. No analytics, external fonts, SDK CDNs or arbitrary continuation redirects.
- Reports expired/used links, network failures and unverified responses without claiming success. The page never asks for a password and never accesses provider sessions.
- `?preview=ready`, `?preview=success`, `?preview=expired`, `?preview=network` are design previews. They never verify an email; success previews are explicitly labelled as previews.

Run `node --test tests/email-action.test.mjs`. UI tests use disposable mocked responses; do not put a real verification code into screenshots, logs or fixtures.

## Spam / delivery

Branding alone cannot guarantee inbox placement, and the exact reason requires the receiving provider's spam explanation and original authentication headers. Without an owned domain, sender identity/reputation still depend on Firebase's shared sending infrastructure. Do not spoof an unverified sender or substitute a personal mailbox.

When an owned domain is available, use Firebase's domain-verification instructions and the sender/provider's exact DNS records. Verify SPF/DKIM and DMARC alignment from a delivered test message before declaring delivery configured; do not publish generic guessed DNS values. Custom HTML remains a separate delivery-backend task. Keep account verification transactional, without tracking pixels, link shorteners or marketing content.

References: [Firebase email customization](https://support.google.com/firebase/answer/7000714), [custom handlers](https://firebase.google.com/docs/auth/custom-email-handler), [custom delivery](https://firebase.google.com/docs/auth/admin/email-action-links).
