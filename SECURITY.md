# Security Policy

## Reporting a Vulnerability

Report security vulnerabilities privately through GitHub Private Vulnerability Reporting on `https://github.com/tempextAI/ga-library/security/advisories/new`.
Do not open a public issue for unpatched security defects.

Include:

- Exact binary version (`ga-library --version`) and OS/architecture.
- Minimal reproduction input and command line.
- Expected versus observed behavior.

We acknowledge verified security reports within four hours and coordinate fixes privately before public disclosure.

## Security Posture

- Workspace code enforces `#![forbid(unsafe_code)]` and zero panics in library paths.
- HTTP servers bind to loopback (`127.0.0.1`) by default and require explicit opt-in for remote hosts.
- All file and archive readers enforce explicit byte and decompression-ratio bounds.
