// Only Lua packages in node_modules need this resolver; resources have none.
exports.CachedInputFileSystem = class {};
exports.ResolverFactory = { createResolver: () => ({ resolveSync: () => false }) };
