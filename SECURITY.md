# Security

contmon only reads from Docker and has no authentication of its own: it is meant to sit behind a reverse proxy that
has it, with Docker reached through a socket proxy that allows only its `GET` calls. Ways to get around that are
security issues: making contmon change anything on the Docker host or call Docker beyond those reads, making it act
for a page of another site, revealing what it keeps hidden (the values of environment variables are kept only as
hashes), or breaking out of its restrictions in the container.

Please report them privately, through
[GitHub's vulnerability reporting](https://github.com/nikarh/contmon/security/advisories/new), not in a public
issue.
