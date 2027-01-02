/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

// https://w3c.github.io/webrtc-pc/#dom-rtccertificate
[Exposed=Window, /* Serializable, */ Pref="dom_webrtc_enabled"]
interface RTCCertificate {
  readonly attribute EpochTimeStamp expires;
  // sequence<RTCDtlsFingerprint> getFingerprints();
};

// https://w3c.github.io/webrtc-pc/#dom-rtccertificateexpiration
dictionary RTCCertificateExpiration {
  [EnforceRange] unsigned long long expires;
};
