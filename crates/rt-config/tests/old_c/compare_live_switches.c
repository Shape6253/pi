// SPDX-License-Identifier: GPL-3.0-only
// The switches set live as rt-config keeps them (src/live_switches.rs) against the C they were (old_ctlenv.h): 400 random runs of
// lines, frame boundaries and reads, each in a process of its own, since the table is the process's
#define PN_HAS_RT_CONFIG 1
#include <sys/wait.h>
#include <unistd.h>
#include "old_ctlenv.h"

#define SAME(a, b) do { long long x_ = (a), y_ = (b); if (x_ != y_) { printf("run %u, step %d, line %d: old %lld, new %lld\n", seed, step, __LINE__, x_, y_); exit(1); } } while (0)

static void a_run(unsigned seed) {
    static vka_ctlenv_tab t = VKA_CTLENV_INIT;
    static vka_ctlenv_line p[VKA_CTLENV_N]; static int st[VKA_CTLENV_N];
    static PnLiveSwitchLine q[PN_LIVE_SWITCHES];
    srand(seed);
    int keys = seed % 2 ? 100 : 12, applied = 0, step = 0;
    SAME(VKA_CTLENV_N, PN_LIVE_SWITCHES); SAME(sizeof p[0].key, sizeof q[0].key); SAME(sizeof p[0].val, sizeof q[0].val);
    for (; step < 2000; step++) {
        char key[80], val[300], a[300], b[300];
        snprintf(key, sizeof key, "T_SWITCH_%d", rand() % keys);
        if (rand() % 20 == 0) { size_t n = (size_t)(rand() % 5 ? 62 + rand() % 4 : 0); memset(key, 'K', n); key[n] = 0; }
        switch (rand() % 8) {
        case 0: {
            int n = vka_ctlenv_apply(&t, p, st);
            SAME(n, pn_live_switches_apply(q));
            for (int i = 0; i < n; i++) { SAME(strcmp(p[i].key, q[i].key), 0); SAME(strcmp(p[i].val, q[i].val), 0); SAME(st[i], q[i].applied); }
            char sw[600] = "", text[600]; size_t sn = 0;   // vka_ctl.c stats_line
            for (int i = 0; i < t.novr && sn < sizeof sw; i++) sn += (size_t)snprintf(sw + sn, sizeof sw - sn, " %s=%s", t.ovr[i].key, t.ovr[i].set ? t.ovr[i].val : "(unset)");
            SAME(sn != 0, pn_live_switches_text(text, sizeof text)); SAME(strcmp(sw, text), 0);
            applied += n; break;
        }
        case 1: case 2: case 3: {
            size_t n = (size_t)(rand() % 4 ? rand() % 9 : rand() % 2 ? 0 : 254 + rand() % 4);
            for (size_t i = 0; i < n; i++) val[i] = (char)(1 + rand() % 255);
            val[n] = 0;
            SAME(vka_ctlenv_queue(&t, key, val), pn_live_switch_queue(key, val)); break;
        }
        default: {
            size_t n = (size_t)(rand() % 3 ? sizeof a : (size_t)(rand() % 12));
            memset(a, 0x55, sizeof a); memset(b, 0x55, sizeof b);
            SAME(vka_ctlenv_get(&t, key, a, n), pn_live_switch_get(key, b, n));
            SAME(memcmp(a, b, sizeof a), 0);
        }
        }
    }
    if (!applied) { printf("run %u applied nothing\n", seed); exit(1); }
}

int main(void) {
    setenv("T_SWITCH_1", "16:9", 1); setenv("T_SWITCH_2", "", 1); setenv("T_SWITCH_3", "a start value", 1);
    for (unsigned seed = 1; seed <= 400; seed++) {
        pid_t pid = fork(); int status = 1;
        if (!pid) { a_run(seed); exit(0); }
        if (pid < 0 || waitpid(pid, &status, 0) != pid || status) { printf("run %u failed\n", seed); return 1; }
    }
    printf("400 runs of 2000 steps: the same\n");
    return 0;
}
