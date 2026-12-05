#ifndef MNTR_H
#define MNTR_H

#include <stdbool.h>
#include <stdint.h>

typedef struct mntr_fs mntr_fs;

typedef struct {
    void *context;
    uint64_t block_size;
    uint64_t size;
    int32_t (*read)(void *context, uint64_t offset, uint8_t *buffer, uint64_t length);
    int32_t (*write)(void *context, uint64_t offset, const uint8_t *buffer, uint64_t length);
    int32_t (*flush)(void *context);
} mntr_device;

typedef struct {
    int64_t seconds;
    int64_t nanoseconds;
} mntr_time;

enum { MNTR_FILE = 0, MNTR_DIRECTORY = 1 };
enum { MNTR_XATTR_EITHER = 0, MNTR_XATTR_CREATE = 1, MNTR_XATTR_REPLACE = 2 };

typedef struct {
    uint64_t id;
    uint64_t parent;
    uint32_t kind;
    uint32_t flags;
    uint64_t size;
    uint64_t allocated;
    uint32_t links;
    mntr_time created;
    mntr_time modified;
    mntr_time changed;
    mntr_time accessed;
} mntr_item_attributes;

typedef struct {
    bool set_created;
    bool set_modified;
    bool set_changed;
    bool set_accessed;
    mntr_time created;
    mntr_time modified;
    mntr_time changed;
    mntr_time accessed;
} mntr_new_times;

typedef struct {
    bool writable;
    uint64_t repaired;
    uint64_t left_for_chkdsk;
    char reason[512];
} mntr_mount_report;

typedef struct {
    uint32_t cluster_size;
    uint64_t total_clusters;
    uint64_t free_clusters;
} mntr_space_info;

typedef struct {
    uint64_t errors;
    uint64_t leaks;
    uint64_t notes;
} mntr_check_summary;

typedef bool (*mntr_entry_sink)(void *context, const char *name, uint64_t id, uint32_t kind, uint64_t cookie);
typedef void (*mntr_name_sink)(void *context, const char *name);

mntr_fs *mntr_mount(mntr_device device, bool writable, mntr_mount_report *report, int32_t *error);
int32_t mntr_unmount(mntr_fs *fs);
int32_t mntr_sync(const mntr_fs *fs);
int32_t mntr_root(const mntr_fs *fs, uint64_t *id);
int32_t mntr_attributes(const mntr_fs *fs, uint64_t id, mntr_item_attributes *out);
int32_t mntr_lookup(const mntr_fs *fs, uint64_t directory, const char *name, mntr_item_attributes *out);
int32_t mntr_read_directory(const mntr_fs *fs, uint64_t directory, uint64_t cookie, mntr_entry_sink sink, void *context, uint64_t *verifier);
int32_t mntr_read(const mntr_fs *fs, uint64_t id, uint64_t offset, uint8_t *buffer, uint64_t length, uint64_t *done);
int32_t mntr_write(const mntr_fs *fs, uint64_t id, uint64_t offset, const uint8_t *buffer, uint64_t length);
int32_t mntr_truncate(const mntr_fs *fs, uint64_t id, uint64_t size);
int32_t mntr_set_times(const mntr_fs *fs, uint64_t id, const mntr_new_times *times, mntr_item_attributes *out);
int32_t mntr_create(const mntr_fs *fs, uint64_t directory, const char *name, uint32_t kind, mntr_item_attributes *out);
int32_t mntr_remove(const mntr_fs *fs, uint64_t directory, const char *name);
int32_t mntr_rename(const mntr_fs *fs, uint64_t from_directory, const char *from, uint64_t to_directory, const char *to, bool replace);
int32_t mntr_xattr_names(const mntr_fs *fs, uint64_t id, mntr_name_sink sink, void *context);
int32_t mntr_xattr_get(const mntr_fs *fs, uint64_t id, const char *name, uint8_t *buffer, uint64_t capacity, uint64_t *length);
int32_t mntr_xattr_set(const mntr_fs *fs, uint64_t id, const char *name, const uint8_t *value, uint64_t length, uint32_t policy);
int32_t mntr_xattr_remove(const mntr_fs *fs, uint64_t id, const char *name);
int32_t mntr_space(const mntr_fs *fs, mntr_space_info *out);
int32_t mntr_check(const mntr_fs *fs, mntr_check_summary *out);

#endif
