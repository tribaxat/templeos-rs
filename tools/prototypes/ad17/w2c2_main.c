/* AD17 T3 (docs/AD17-Runtime.md): host entry of a module translated to C by w2c2.
 * Build with -DMOD=m5_rustc -DHDR='"rustc.h"' (or m4_wild / "wild.h"); runtime.sh does.
 * Runs the module's _start under w2c2's POSIX WASI library with the directory $ROOT
 * pre-opened as "/", as Wasmtime's --dir "$ROOT::/" does for the T1 probe. */
#include <stdio.h>
#include <stdlib.h>
#include "w2c2_base.h"
#include "wasi.h"
#include HDR

#define CAT2(a, b) a##b
#define CAT(a, b) CAT2(a, b)
#define INST CAT(MOD, Instance)

void trap(Trap t) {
    fprintf(stderr, "TRAP: %s\n", trapDescription(t));
    abort();
}

wasmMemory* wasiMemory(wasmModuleInstance* i) {
    return CAT(MOD, Export6_memory)((INST*)i);
}

/* rustc.wasm imports the playground's link hook; a staticlib build never calls it. */
U32 i10_playground5_spawn(wasmModuleInstance* i, U32 a, U32 b) {
    (void)i; (void)a; (void)b;
    fprintf(stderr, "playground::spawn called\n");
    abort();
}

extern char** environ;

int main(int argc, char* argv[]) {
    const char* root = getenv("ROOT");
    INST instance;
    if (root == NULL || !wasiInit(argc, argv, environ) || !wasiPreopenDirectory(root, "/", NULL)) {
        fprintf(stderr, "WASI set-up failed (is ROOT set?)\n");
        return 1;
    }
    CAT(MOD, Instantiate)(&instance, NULL);
    CAT(MOD, Export6_X5Fstart)(&instance);
    CAT(MOD, FreeInstance)(&instance);
    return 0;
}
