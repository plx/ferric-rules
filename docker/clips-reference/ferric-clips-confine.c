/* Runs a program that cannot change any file, as in the read-only container.

       ferric-clips-confine PROGRAM [ARGUMENT...]

   Landlock needs no privilege, stops root as well, and holds for everything
   that the program starts. The files that are open already stay usable. */
#define _GNU_SOURCE

#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/prctl.h>
#include <unistd.h>

/* The kernel's interface, from linux/landlock.h and asm-generic/unistd.h. The
   toolchain's kernel headers are older than Landlock. */
#define LANDLOCK_CREATE_RULESET 444
#define LANDLOCK_ADD_RULE 445
#define LANDLOCK_RESTRICT_SELF 446
#define LANDLOCK_CREATE_RULESET_VERSION 1U
#define LANDLOCK_RULE_PATH_BENEATH 1
#define ACCESS_WRITE_FILE (1U << 1)
#define ACCESS_REMOVE_AND_MAKE (0x1ffU << 4) /* files and directories */
/* For truncate(2), which CLIPS never calls, and only since Linux 6.2. */
#define ACCESS_TRUNCATE (1U << 14)
#define TRUNCATE_VERSION 3

struct ruleset_attributes {
  uint64_t handled_access;
};

struct path_attributes {
  uint64_t allowed_access;
  int32_t parent;
} __attribute__((packed));

static void fail(const char *message) {
  fprintf(stderr, "ferric CLIPS confinement: %s: %s\n", message,
          strerror(errno));
  exit(126);
}

int main(int argc, char **argv) {
  struct ruleset_attributes writes = {ACCESS_WRITE_FILE |
                                      ACCESS_REMOVE_AND_MAKE};
  struct path_attributes null_device = {ACCESS_WRITE_FILE, -1};
  int ruleset;

  if (argc < 2) {
    errno = EINVAL;
    fail("no program given");
  }
  const long version = syscall(LANDLOCK_CREATE_RULESET, NULL, 0,
                               LANDLOCK_CREATE_RULESET_VERSION);
  if (version < 1) {
    fail("the kernel must be Linux 5.13 or later with Landlock enabled");
  }
  if (version >= TRUNCATE_VERSION) {
    writes.handled_access |= ACCESS_TRUNCATE;
  }
  ruleset = (int)syscall(LANDLOCK_CREATE_RULESET, &writes, sizeof(writes), 0);
  null_device.parent = open("/dev/null", O_PATH | O_CLOEXEC);
  if (ruleset < 0 || null_device.parent < 0 ||
      syscall(LANDLOCK_ADD_RULE, ruleset, LANDLOCK_RULE_PATH_BENEATH,
              &null_device, 0) != 0 ||
      prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 ||
      syscall(LANDLOCK_RESTRICT_SELF, ruleset, 0) != 0) {
    fail("could not make the file system read-only");
  }
  (void)close(ruleset);
  (void)close(null_device.parent);
  execv(argv[1], argv + 1);
  fail(argv[1]);
}
