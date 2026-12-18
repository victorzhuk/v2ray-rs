#define _GNU_SOURCE
#include <fcntl.h>
#include <linux/memfd.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>
#include <wayland-client.h>
#include <xkbcommon/xkbcommon.h>
#include "virtual-keyboard-protocol.h"

static struct wl_seat *seat;
static struct zwp_virtual_keyboard_manager_v1 *manager;
static struct zwp_virtual_keyboard_v1 *vk;
static uint32_t t = 0;

static void reg_global(void *data, struct wl_registry *reg, uint32_t name,
                       const char *iface, uint32_t ver) {
    (void)data;
    if (strcmp(iface, "wl_seat") == 0 && !seat) {
        seat = wl_registry_bind(reg, name, &wl_seat_interface, ver < 7 ? ver : 7);
    } else if (strcmp(iface, "zwp_virtual_keyboard_manager_v1") == 0) {
        manager = wl_registry_bind(reg, name, &zwp_virtual_keyboard_manager_v1_interface, 1);
    }
}
static const struct wl_registry_listener reg_listener = { .global = reg_global };

static int send_keymap(void) {
    struct xkb_context *ctx = xkb_context_new(XKB_CONTEXT_NO_FLAGS);
    if (!ctx) return -1;
    struct xkb_rule_names names = { .rules = "evdev", .model = "pc105",
        .layout = "us", .variant = "", .options = "" };
    struct xkb_keymap *km = xkb_keymap_new_from_names(ctx, &names, XKB_KEYMAP_COMPILE_NO_FLAGS);
    if (!km) return -1;
    char *s = xkb_keymap_get_as_string(km, XKB_KEYMAP_FORMAT_TEXT_V1);
    size_t len = strlen(s) + 1;
    int fd = memfd_create("wlinject-keymap", MFD_CLOEXEC);
    if (fd < 0) return -1;
    if (write(fd, s, len) != (ssize_t)len) return -1;
    zwp_virtual_keyboard_v1_keymap(vk, WL_KEYBOARD_KEYMAP_FORMAT_XKB_V1, fd, len);
    close(fd);
    free(s);
    xkb_keymap_unref(km);
    xkb_context_unref(ctx);
    return 0;
}

int main(void) {
    struct wl_display *dpy = wl_display_connect(NULL);
    if (!dpy) { fprintf(stderr, "no display\n"); return 1; }
    struct wl_registry *reg = wl_display_get_registry(dpy);
    wl_registry_add_listener(reg, &reg_listener, NULL);
    wl_display_roundtrip(dpy);
    if (!seat || !manager) { fprintf(stderr, "missing seat/manager\n"); return 1; }
    vk = zwp_virtual_keyboard_manager_v1_create_virtual_keyboard(manager, seat);
    if (send_keymap() != 0) { fprintf(stderr, "keymap failed\n"); return 1; }
    if (wl_display_roundtrip(dpy) < 0) { fprintf(stderr, "roundtrip failed\n"); return 1; }
    puts("ready");
    fflush(stdout);
    char line[256];
    while (fgets(line, sizeof line, stdin)) {
        unsigned code, state;
        char cmd[32];
        if (sscanf(line, "%31s %u %u", cmd, &code, &state) == 3 && strcmp(cmd, "key") == 0) {
            zwp_virtual_keyboard_v1_key(vk, t, code, state);
            t += 10;
            wl_display_flush(dpy);
        } else if (sscanf(line, "%31s %u", cmd, &code) == 2 && strcmp(cmd, "mods") == 0) {
            zwp_virtual_keyboard_v1_modifiers(vk, code, 0, 0, 0);
            wl_display_flush(dpy);
        } else if (strcmp(line, "quit\n") == 0) {
            break;
        }
        if (wl_display_dispatch_pending(dpy) < 0) break;
    }
    // Keep the virtual keyboard device present when the command writer closes
    // (for example after an exec). The harness kills this process on stop.
    while (1) pause();
    zwp_virtual_keyboard_v1_destroy(vk);
    wl_display_roundtrip(dpy);
    wl_display_disconnect(dpy);
    return 0;
}
