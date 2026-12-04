// Calls WofuDesk's core entry point exactly like the Flutter runner does,
// so `--wofu-*` commands can be tested without building the app bundle.
//   WOFU_DYLIB=path/to/liblibwofudesk.dylib ./harness --wofu-whoami
#include <dlfcn.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>

int main(void) {
    const char *lib = getenv("WOFU_DYLIB");
    void *h = dlopen(lib, RTLD_NOW);
    if (!h) {
        fprintf(stderr, "dlopen: %s\n", dlerror());
        return 2;
    }
    bool (*core_main)(void) = (bool (*)(void))dlsym(h, "wofudesk_core_main");
    if (!core_main) {
        fprintf(stderr, "symbol wofudesk_core_main not found\n");
        return 2;
    }
    // --wofu-* commands exit the process themselves; reaching here means the
    // argument was not handled by our code.
    bool start_ui = core_main();
    fprintf(stderr, "core_main returned %d (command not handled)\n", start_ui);
    return 3;
}
