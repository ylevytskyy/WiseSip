# Test vectors

Data files, parsed by `tests/vectors.rs`. They are never edited by hand.

- `rfc1321-a5.txt`: lines 1138-1147 of https://www.rfc-editor.org/rfc/rfc1321.txt (Appendix A.5, "Test suite"), copied verbatim, including the RFC's own line wraps.
- `SHA256ShortMsg.rsp`, `SHA256LongMsg.rsp`: NIST CAVP "SHA Test Vectors for Hashing Byte-Oriented Messages" (SHAVS, CAVS 11.0), unmodified, from
  https://csrc.nist.gov/CSRC/media/Projects/Cryptographic-Algorithm-Validation-Program/documents/shs/shabytetestvectors.zip
  (linked from https://csrc.nist.gov/projects/cryptographic-algorithm-validation-program/secure-hashing).
  Zip SHA-256 as downloaded 2026-11-15: 929ef80b7b3418aca026643f6f248815913b60e01741a44bba9e118067f4c9b8.
