// Stub implementation of the Luau native code generator C API for targets
// without JIT codegen support (e.g. 32-bit ARMv7 and x86 Android).
//
// Exports the symbols declared in luacodegen.h so downstream Rust/C++ callers
// link cleanly and fall back to the Luau bytecode interpreter at runtime.

#include "luacodegen.h"

int luau_codegen_supported(void)
{
    return 0;
}

void luau_codegen_create(lua_State* L)
{
    (void)L;
}

void luau_codegen_compile(lua_State* L, int idx)
{
    (void)L;
    (void)idx;
}

void luau_codegen_compile_native(lua_State* L, int idx)
{
    (void)L;
    (void)idx;
}
