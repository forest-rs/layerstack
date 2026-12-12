# Changelog

## Unreleased

- Reduce temporary and retained memory when planning meshes. Reuse vertices
  directly by point when possible and gather only the source maps needed by
  the mesh's primvars.
