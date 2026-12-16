# Verify the embedded TypeScript compiler

Use Node.js 24.22.1 and npm 11.19.1 from this directory. The checked-in
archive was verified on Windows x64. Keep the Node version fixed because
its compression library can affect the gzip bytes.

```sh
npm ci --ignore-scripts --no-audit --no-fund
node build.js --check
```

The check rebuilds from the locked packages and local sources in memory.
It compares every byte of `../compiler.js.gz` and also checks
`../../../sdk/typescript/lua.d.ts` with line endings normalized.
A missing or changed output fails the command without rewriting either file.

After an intentional compiler update, run `npm run build`, inspect both
outputs and repeat the check. The server embeds the archive at build time.
