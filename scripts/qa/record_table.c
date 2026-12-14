// Direct-addressed records in a 64 MiB key space. All three layouts
// contain the same 128 occupied identifiers. Verify every balance twice.
#define _POSIX_C_SOURCE 200809L
#include <assert.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

#ifdef NDEBUG
#error This benchmark requires assertions
#endif

enum { BYTES = 64 * 1024 * 1024, ROWS = 128, STRIDE = BYTES / ROWS };
struct entry { uint64_t key, balance; };

static off_t record_pos(int row) { return row * STRIDE + 1328; }
static uint64_t balance(int i) { return 10000 + i * 5; }

static struct entry read_row(int fd, off_t pos) {
    struct entry value;
    assert(pread(fd, &value, sizeof value, pos) == sizeof value);
    return value;
}

static void store(int fd, int row, uint64_t value) {
    struct entry data = {row + 1, value};
    assert(pwrite(fd, &data, sizeof data, record_pos(row)) == sizeof data);
}

static void populate(int fd, int layout) {
    assert(ftruncate(fd, BYTES) == 0);
    if (layout != 0) {
        static unsigned char page[64 * 1024];
        if (layout == 2) memset(page, 0xa5, sizeof page);
        for (off_t pos = 0; pos < BYTES; pos += sizeof page) {
            assert(pwrite(fd, page, sizeof page, pos) == sizeof page);
        }
    }
    for (int row = 0; row < ROWS; row++) store(fd, row, balance(row));
    assert(fsync(fd) == 0 && close(fd) == 0);
}

int main(int argc, char **argv) {
    int reader = argc == 4 && strcmp(argv[3], "read") == 0;
    assert(argc == 3 || reader);
    const char *path = getenv("AOS_FIXTURE");
    assert(path && *path);
    int group = atoi(argv[1]), layout = atoi(argv[2]);
    assert(group >= 0 && group < ROWS && layout >= 0 && layout <= 2);
    int mode = reader ? O_RDONLY : O_RDWR;
    int fd = open(path, group ? mode : O_RDWR | O_CREAT | O_EXCL, 0600);
    assert(fd >= 0);
    if (!group) {
        populate(fd, layout);
        return 0;
    }
    struct stat st;
    assert(fstat(fd, &st) == 0 && st.st_size == BYTES);
    uint64_t pad = layout == 2 ? UINT64_C(0xa5a5a5a5a5a5a5a5) : 0;
    for (int i = 0; i < ROWS; i++) {
        struct entry existing = read_row(fd, record_pos(i));
        struct entry missing = read_row(fd, record_pos(i) + STRIDE / 2);
        assert(existing.key == (uint64_t)i + 1 && existing.balance == balance(i));
        assert(missing.key == pad && missing.balance == pad);
    }
    if (!reader) {
        store(fd, 0, balance(0) - group);
        store(fd, group, balance(group) + group);
        assert(fsync(fd) == 0);
    }
    assert(close(fd) == 0);
    fd = open(path, O_RDONLY);
    assert(fd >= 0);
    for (int i = 0; i < ROWS; i++) {
        struct entry actual = read_row(fd, record_pos(i));
        int delta = reader ? 0 : i == 0 ? -group : i == group ? group : 0;
        assert(actual.balance == balance(i) + delta);
    }
    assert(close(fd) == 0);
    printf("group=%d ok blocks=%lld\n", group, (long long)st.st_blocks);
    return 0;
}
