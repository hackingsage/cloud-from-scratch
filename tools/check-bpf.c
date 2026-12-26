// Can this machine run project 7, the tracer?  gcc -o check-bpf tools/check-bpf.c && sudo ./check-bpf
// Loads the smallest eBPF program there is, and attaches it to every system call for a moment.
#include <errno.h>
#include <linux/bpf.h>
#include <linux/perf_event.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/syscall.h>
#include <unistd.h>

static void need(int ok, const char *step) {
    if (ok) return;
    fprintf(stderr, "bpf: %s: %s\n", step, strerror(errno));
    exit(1);
}

int main(void) {
    need(access("/sys/kernel/btf/vmlinux", R_OK) == 0, "type information of the kernel");

    struct bpf_insn program[] = {
        {.code = BPF_ALU64 | BPF_MOV | BPF_K, .dst_reg = BPF_REG_0, .imm = 0}, // r0 = 0
        {.code = BPF_JMP | BPF_EXIT},                                         // return r0
    };
    union bpf_attr load;
    memset(&load, 0, sizeof load);
    load.prog_type = BPF_PROG_TYPE_TRACEPOINT;
    load.insns = (uintptr_t)program;
    load.insn_cnt = 2;
    load.license = (uintptr_t)"GPL";
    int prog = syscall(SYS_bpf, BPF_PROG_LOAD, &load, sizeof load);
    need(prog >= 0, "load a program");

    FILE *f = fopen("/sys/kernel/tracing/events/raw_syscalls/sys_enter/id", "r");
    need(f != NULL, "find the tracepoint");
    unsigned id = 0;
    need(fscanf(f, "%u", &id) == 1, "read the tracepoint's number");
    fclose(f);

    struct perf_event_attr event;
    memset(&event, 0, sizeof event);
    event.size = sizeof event;
    event.type = PERF_TYPE_TRACEPOINT;
    event.config = id;
    event.sample_period = 1;
    int fd = syscall(SYS_perf_event_open, &event, -1, 0, -1, PERF_FLAG_FD_CLOEXEC); // everyone, on processor 0
    need(fd >= 0, "open the tracepoint");
    need(ioctl(fd, PERF_EVENT_IOC_SET_BPF, prog) == 0, "attach the program");
    need(ioctl(fd, PERF_EVENT_IOC_ENABLE, 0) == 0, "switch it on");

    puts("bpf: ok");
}
