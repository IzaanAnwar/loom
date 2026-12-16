#ifndef LOOM_DESKTOP_H
#define LOOM_DESKTOP_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct LoomDesktopCore LoomDesktopCore;
LoomDesktopCore *loom_desktop_open(const char *options, char **error);
char *loom_desktop_call(const LoomDesktopCore *core, const char *name, const char *args);
char *loom_desktop_changes_poll(const LoomDesktopCore *core, int64_t after_seq, uint32_t limit);
void loom_desktop_close(LoomDesktopCore *core);
void loom_desktop_string_free(char *value);

#ifdef __cplusplus
}
#endif

#endif
