// Test-only: observe the statuses that CEF's own Linux parents reap, without
// ptrace, sandbox changes, or replacing any signal handler. PIDs in zygote
// records are relative to its PID namespace; the /proc probe tracks host PIDs.
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <string.h>
#include <sys/resource.h>
#include <sys/wait.h>
#include <unistd.h>

static int audit_target(pid_t pid) {
    const char* executable = program_invocation_short_name;
    if (strncmp(executable, "desegnos-cef-worker", sizeof("desegnos-cef-worker")-1) == 0) return 1;
    if (pid <= 0 || strcmp(executable, "desegnos-gpui") != 0) return 0;
    int saved_errno = errno;
    // Check the GPUI worker before the wait consumes /proc/<pid>. Other
    // editor children (backend, portal helpers) are outside this assertion.
    char path[80], name[24];
    snprintf(path, sizeof(path), "/proc/%d/comm", (int)pid);
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    ssize_t n = fd < 0 ? -1 : read(fd, name, sizeof(name));
    if (fd >= 0) close(fd);
    errno = saved_errno;
    return n >= 12 && memcmp(name, "desegnos-cef", 12) == 0 ? 2 : 0;
}

static void audit(int target, const char* call, pid_t pid, int code, int signal) {
    if (target) {
        int saved_errno = errno;
        char line[200];
        int len = snprintf(line, sizeof(line),
            "CEF_WAIT %s parent=%d child=%d exit=%d signal=%d process=%s\n",
            call, getpid(), pid, code, signal, target==2 ? "worker" : "subprocess");
        if (len > 0 && len < (int)sizeof(line)) {
            ssize_t ignored = write(STDERR_FILENO, line, (size_t)len);
            (void)ignored;
        }
        errno = saved_errno;
    }
}

static void audit_status(int target, const char* call, pid_t pid, const int* status) {
    if (!target || pid <= 0 || status == NULL) return;
    if (WIFEXITED(*status)) audit(target, call, pid, WEXITSTATUS(*status), 0);
    if (WIFSIGNALED(*status)) audit(target, call, pid, 0, WTERMSIG(*status));
}

pid_t waitpid(pid_t pid, int* status, int options) {
    pid_t (*next)(pid_t, int*, int) = dlsym(RTLD_NEXT, "waitpid");
    int target = audit_target(pid);
    int observed;
    int* result_status = target && status == NULL ? &observed : status;
    pid_t result = next(pid, result_status, options);
    audit_status(target, "waitpid", result, result_status);
    return result;
}

pid_t wait4(pid_t pid, int* status, int options, struct rusage* usage) {
    pid_t (*next)(pid_t, int*, int, struct rusage*) = dlsym(RTLD_NEXT, "wait4");
    int target = audit_target(pid);
    int observed;
    int* result_status = target && status == NULL ? &observed : status;
    pid_t result = next(pid, result_status, options, usage);
    audit_status(target, "wait4", result, result_status);
    return result;
}

int waitid(idtype_t type, id_t id, siginfo_t* info, int options) {
    int (*next)(idtype_t, id_t, siginfo_t*, int) = dlsym(RTLD_NEXT, "waitid");
    int target = audit_target(type == P_PID ? (pid_t)id : -1);
    int result = next(type, id, info, options);
    if (result == 0 && info != NULL && info->si_pid > 0 && !(options & WNOWAIT)) {
        if (info->si_code == CLD_EXITED) audit(target, "waitid", info->si_pid, info->si_status, 0);
        if (info->si_code == CLD_KILLED || info->si_code == CLD_DUMPED)
            audit(target, "waitid", info->si_pid, 0, info->si_status);
    }
    return result;
}

int kill(pid_t pid, int sig) {
    int (*next)(pid_t, int) = dlsym(RTLD_NEXT, "kill");
    int result = next(pid, sig);
    if (result == 0 && pid > 0 && sig == SIGTERM && audit_target(-1) == 1) {
        int saved_errno = errno;
        char line[128];
        int len = snprintf(line, sizeof(line), "CEF_SIGNAL sender=%d child=%d signal=%d\n",
                           getpid(), pid, sig);
        if (len > 0 && len < (int)sizeof(line)) {
            ssize_t ignored = write(STDERR_FILENO, line, (size_t)len);
            (void)ignored;
        }
        errno = saved_errno;
    }
    return result;
}
