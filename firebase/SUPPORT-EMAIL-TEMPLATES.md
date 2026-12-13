# Firebase Support request — submitted

Submitted on 2026-12-13 through the official email-delivery support form, with the user's explicit approval. The page confirmed **Request Sent** and that the request was submitted. No case number was shown on the confirmation page. Firebase states it usually responds within two business days, subject to request volume. The project template restriction remains unresolved pending their response.

Destination: [Firebase Authentication email support](https://firebase.google.com/support/troubleshooter/auth/email/help)

Subject: Authentication email branding updates blocked — muisland-3ddb8

Hello Firebase Support,

I maintain MuIsland, project ID `muisland-3ddb8`. Authentication email template edits are blocked in the console. Saving ordinary verification-email sender and subject changes produces:

“Email template updates are currently unavailable for this project.”

Could you review the restriction and enable supported email template customization, or explain the requirements we need to meet?

Requested configuration:

- Sender display name: MuIsland
- Sender address: verify@muisland-3ddb8.firebaseapp.com (the existing Firebase-managed domain)
- Subject: Confirm your email · MuIsland
- Custom action URL: https://muhameho.github.io/Muisland/auth/

The custom page is deployed and tested. It validates this project's verification links, requires an explicit user click, and preserves other email actions through the official project handler. We are not requesting changes to authentication enforcement, credentials or access rules. We currently have no owned sender domain and use Firebase's standard transactional verification email delivery.

Some verification messages have been reported as spam. Please also advise whether the project's sending status or template restriction affects delivery and whether any remediation is required on the project's side.

Thank you.
