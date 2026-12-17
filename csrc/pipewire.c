// A flat C interface to the parts of libpipewire that flux-audio uses.
//
// Much of the PipeWire client API is inline functions and macros over method tables (pw_core_sync,
// pw_registry_bind, pw_metadata_set_property, the loop utilities, SPA pod builders), which no binding
// generator can turn into symbols. This file compiles them into plain functions taking opaque pointers and
// scalars, so the Rust side depends on no struct layout. Event tables are defined here and forward to
// callbacks with flattened arguments.

#include <errno.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>

#include <pipewire/extensions/metadata.h>
#include <pipewire/filter.h>
#include <pipewire/pipewire.h>
#include <spa/param/audio/format-utils.h>
#include <spa/utils/string.h>

// The Rust side mirrors these values.
_Static_assert(PW_LINK_STATE_ERROR == -2 && PW_LINK_STATE_PAUSED == 3 && PW_LINK_STATE_ACTIVE == 4, "link states");
_Static_assert(PW_FILTER_STATE_ERROR == -1 && PW_FILTER_STATE_UNCONNECTED == 0, "filter states");
_Static_assert(PW_STREAM_STATE_ERROR == -1 && PW_STREAM_STATE_UNCONNECTED == 0 && PW_STREAM_STATE_PAUSED == 2,
               "stream states");
_Static_assert(PW_ID_CORE == 0 && SPA_ID_INVALID == UINT32_MAX, "ids");

// One registered set of event callbacks. `data` goes to callbacks run on the main loop, `rt_data` to the
// real-time ones (the filter's process callback).
struct fa_listener {
    struct spa_hook hook;
    void *data;
    void *rt_data;
    void *cb[2];
};

static struct fa_listener *listener_new(void *data, void *rt_data, void *cb0, void *cb1) {
    struct fa_listener *l = calloc(1, sizeof *l);
    if (!l) abort();
    l->data = data;
    l->rt_data = rt_data;
    l->cb[0] = cb0;
    l->cb[1] = cb1;
    return l;
}

void fa_listener_free(struct fa_listener *l) {
    if (!l) return;
    spa_hook_remove(&l->hook);
    free(l);
}

// --- Setup, loops and sources ---

void fa_init(void) { pw_init(NULL, NULL); }

void fa_deinit(void) { pw_deinit(); }

struct pw_main_loop *fa_main_loop_new(void) { return pw_main_loop_new(NULL); }

struct pw_loop *fa_main_loop_get_loop(struct pw_main_loop *m) { return pw_main_loop_get_loop(m); }

int fa_main_loop_run(struct pw_main_loop *m) { return pw_main_loop_run(m); }

int fa_main_loop_quit(struct pw_main_loop *m) { return pw_main_loop_quit(m); }

void fa_main_loop_destroy(struct pw_main_loop *m) { pw_main_loop_destroy(m); }

struct spa_source *fa_loop_add_signal(struct pw_loop *loop, int signo, void (*cb)(void *, int), void *data) {
    return pw_loop_add_signal(loop, signo, cb, data);
}

struct spa_source *fa_loop_add_timer(struct pw_loop *loop, void (*cb)(void *, uint64_t), void *data) {
    return pw_loop_add_timer(loop, cb, data);
}

struct spa_source *fa_loop_add_io(struct pw_loop *loop, int fd, void (*cb)(void *, int, uint32_t), void *data) {
    return pw_loop_add_io(loop, fd, SPA_IO_IN, false, cb, data);
}

// Arms the timer to fire after value_ns and then every interval_ns (0: once); value_ns 0 disarms it.
int fa_loop_update_timer(struct pw_loop *loop, struct spa_source *source, int64_t value_ns, int64_t interval_ns) {
    struct timespec value = {value_ns / SPA_NSEC_PER_SEC, value_ns % SPA_NSEC_PER_SEC};
    struct timespec interval = {interval_ns / SPA_NSEC_PER_SEC, interval_ns % SPA_NSEC_PER_SEC};
    return pw_loop_update_timer(loop, source, value_ns ? &value : NULL, interval_ns ? &interval : NULL, false);
}

void fa_loop_destroy_source(struct pw_loop *loop, struct spa_source *source) { pw_loop_destroy_source(loop, source); }

int fa_loop_iterate(struct pw_loop *loop, int timeout_ms) {
    pw_loop_enter(loop);
    int res = pw_loop_iterate(loop, timeout_ms);
    pw_loop_leave(loop);
    return res;
}

// --- Properties ---

struct pw_properties *fa_props_new(void) { return pw_properties_new(NULL, NULL); }

void fa_props_set(struct pw_properties *props, const char *key, const char *value) {
    pw_properties_set(props, key, value);
}

void fa_props_free(struct pw_properties *props) { pw_properties_free(props); }

const char *fa_dict_lookup(const struct spa_dict *dict, const char *key) {
    return dict ? spa_dict_lookup(dict, key) : NULL;
}

// --- Context and core ---

struct pw_context *fa_context_new(struct pw_main_loop *m) {
    return pw_context_new(pw_main_loop_get_loop(m), NULL, 0);
}

void fa_context_destroy(struct pw_context *ctx) { pw_context_destroy(ctx); }

struct pw_core *fa_context_connect(struct pw_context *ctx) { return pw_context_connect(ctx, NULL, 0); }

int fa_core_disconnect(struct pw_core *core) { return pw_core_disconnect(core); }

static void core_done(void *data, uint32_t id, int seq) {
    struct fa_listener *l = data;
    if (l->cb[0]) ((void (*)(void *, uint32_t, int))l->cb[0])(l->data, id, seq);
}

// Only fatal errors on the core itself, the connection to the server going away.
static void core_error(void *data, uint32_t id, int seq, int res, const char *message) {
    struct fa_listener *l = data;
    (void)seq;
    if (id == PW_ID_CORE && res == -EPIPE && l->cb[1])
        ((void (*)(void *, const char *))l->cb[1])(l->data, message ? message : "");
}

static const struct pw_core_events core_events = {
    .version = PW_VERSION_CORE_EVENTS,
    .done = core_done,
    .error = core_error,
};

struct fa_listener *fa_core_add_listener(struct pw_core *core, void (*done)(void *, uint32_t, int),
                                         void (*lost)(void *, const char *), void *data) {
    struct fa_listener *l = listener_new(data, NULL, (void *)done, (void *)lost);
    pw_core_add_listener(core, &l->hook, &core_events, l);
    return l;
}

int fa_core_sync(struct pw_core *core) { return pw_core_sync(core, PW_ID_CORE, 0); }

static struct pw_proxy *create_object(struct pw_core *core, const char *factory, const char *type, uint32_t version,
                                      struct pw_properties *props) {
    return pw_core_create_object(core, factory, type, version, &props->dict, 0);
}

struct pw_proxy *fa_core_create_node(struct pw_core *core, const char *factory, struct pw_properties *props) {
    return create_object(core, factory, PW_TYPE_INTERFACE_Node, PW_VERSION_NODE, props);
}

struct pw_proxy *fa_core_create_link(struct pw_core *core, struct pw_properties *props) {
    return create_object(core, "link-factory", PW_TYPE_INTERFACE_Link, PW_VERSION_LINK, props);
}

void fa_proxy_destroy(void *proxy) { pw_proxy_destroy(proxy); }

// --- Registry ---

enum fa_global_type { FA_GLOBAL_OTHER, FA_GLOBAL_METADATA, FA_GLOBAL_PORT, FA_GLOBAL_NODE };

struct pw_registry *fa_core_get_registry(struct pw_core *core) {
    return pw_core_get_registry(core, PW_VERSION_REGISTRY, 0);
}

static void registry_global(void *data, uint32_t id, uint32_t permissions, const char *type, uint32_t version,
                            const struct spa_dict *props) {
    struct fa_listener *l = data;
    (void)permissions;
    (void)version;
    int kind = FA_GLOBAL_OTHER;
    if (spa_streq(type, PW_TYPE_INTERFACE_Metadata)) kind = FA_GLOBAL_METADATA;
    else if (spa_streq(type, PW_TYPE_INTERFACE_Port)) kind = FA_GLOBAL_PORT;
    else if (spa_streq(type, PW_TYPE_INTERFACE_Node)) kind = FA_GLOBAL_NODE;
    ((void (*)(void *, uint32_t, int, const struct spa_dict *))l->cb[0])(l->data, id, kind, props);
}

static void registry_global_remove(void *data, uint32_t id) {
    struct fa_listener *l = data;
    ((void (*)(void *, uint32_t))l->cb[1])(l->data, id);
}

static const struct pw_registry_events registry_events = {
    .version = PW_VERSION_REGISTRY_EVENTS,
    .global = registry_global,
    .global_remove = registry_global_remove,
};

struct fa_listener *fa_registry_add_listener(struct pw_registry *registry,
                                             void (*global)(void *, uint32_t, int, const struct spa_dict *),
                                             void (*global_remove)(void *, uint32_t), void *data) {
    struct fa_listener *l = listener_new(data, NULL, (void *)global, (void *)global_remove);
    pw_registry_add_listener(registry, &l->hook, &registry_events, l);
    return l;
}

struct pw_metadata *fa_registry_bind_metadata(struct pw_registry *registry, uint32_t id) {
    return pw_registry_bind(registry, id, PW_TYPE_INTERFACE_Metadata, PW_VERSION_METADATA, 0);
}

struct pw_node *fa_registry_bind_node(struct pw_registry *registry, uint32_t id) {
    return pw_registry_bind(registry, id, PW_TYPE_INTERFACE_Node, PW_VERSION_NODE, 0);
}

// --- Metadata ---

static int metadata_property(void *data, uint32_t subject, const char *key, const char *type, const char *value) {
    struct fa_listener *l = data;
    (void)type;
    ((void (*)(void *, uint32_t, const char *, const char *))l->cb[0])(l->data, subject, key, value);
    return 0;
}

static const struct pw_metadata_events metadata_events = {
    .version = PW_VERSION_METADATA_EVENTS,
    .property = metadata_property,
};

struct fa_listener *fa_metadata_add_listener(struct pw_metadata *metadata,
                                             void (*property)(void *, uint32_t, const char *, const char *),
                                             void *data) {
    struct fa_listener *l = listener_new(data, NULL, (void *)property, NULL);
    pw_metadata_add_listener(metadata, &l->hook, &metadata_events, l);
    return l;
}

int fa_metadata_set(struct pw_metadata *metadata, uint32_t subject, const char *key, const char *type,
                    const char *value) {
    return pw_metadata_set_property(metadata, subject, key, type, value);
}

// --- Proxies, links and nodes ---

static void proxy_removed(void *data) {
    struct fa_listener *l = data;
    ((void (*)(void *))l->cb[0])(l->data);
}

static void proxy_error(void *data, int seq, int res, const char *message) {
    struct fa_listener *l = data;
    (void)seq;
    (void)res;
    ((void (*)(void *, const char *))l->cb[1])(l->data, message);
}

static const struct pw_proxy_events proxy_events = {
    .version = PW_VERSION_PROXY_EVENTS,
    .removed = proxy_removed,
    .error = proxy_error,
};

struct fa_listener *fa_proxy_add_listener(struct pw_proxy *proxy, void (*removed)(void *),
                                          void (*error)(void *, const char *), void *data) {
    struct fa_listener *l = listener_new(data, NULL, (void *)removed, (void *)error);
    pw_proxy_add_listener(proxy, &l->hook, &proxy_events, l);
    return l;
}

static void link_info(void *data, const struct pw_link_info *info) {
    struct fa_listener *l = data;
    if (!info) return;
    ((void (*)(void *, int, const char *))l->cb[0])(l->data, info->state, info->error);
}

static const struct pw_link_events link_events = {
    .version = PW_VERSION_LINK_EVENTS,
    .info = link_info,
};

struct fa_listener *fa_link_add_listener(struct pw_proxy *link, void (*info)(void *, int, const char *), void *data) {
    struct fa_listener *l = listener_new(data, NULL, (void *)info, NULL);
    pw_link_add_listener((struct pw_link *)link, &l->hook, &link_events, l);
    return l;
}

// Passes the node's properties, which may be NULL.
static void node_info(void *data, const struct pw_node_info *info) {
    struct fa_listener *l = data;
    if (!info) return;
    ((void (*)(void *, const struct spa_dict *))l->cb[0])(l->data, info->props);
}

static const struct pw_node_events node_events = {
    .version = PW_VERSION_NODE_EVENTS,
    .info = node_info,
};

struct fa_listener *fa_node_add_listener(struct pw_node *node, void (*info)(void *, const struct spa_dict *),
                                         void *data) {
    struct fa_listener *l = listener_new(data, NULL, (void *)info, NULL);
    pw_node_add_listener(node, &l->hook, &node_events, l);
    return l;
}

// --- Filter ---

// The process callback gets the graph's sample rate, or 0 when the position is unknown.
static void filter_process(void *data, struct spa_io_position *position) {
    struct fa_listener *l = data;
    uint32_t rate = position ? position->clock.rate.denom : 0;
    ((void (*)(void *, uint32_t))l->cb[0])(l->rt_data, rate);
}

static void filter_state_changed(void *data, enum pw_filter_state old, enum pw_filter_state state,
                                 const char *error) {
    struct fa_listener *l = data;
    (void)old;
    ((void (*)(void *, int, const char *))l->cb[1])(l->data, state, error);
}

static const struct pw_filter_events filter_events = {
    .version = PW_VERSION_FILTER_EVENTS,
    .state_changed = filter_state_changed,
    .process = filter_process,
};

struct pw_filter *fa_filter_new(struct pw_core *core, const char *name, struct pw_properties *props) {
    return pw_filter_new(core, name, props);
}

struct fa_listener *fa_filter_add_listener(struct pw_filter *filter, void (*process)(void *, uint32_t),
                                           void (*state_changed)(void *, int, const char *), void *data,
                                           void *rt_data) {
    struct fa_listener *l = listener_new(data, rt_data, (void *)process, (void *)state_changed);
    pw_filter_add_listener(filter, &l->hook, &filter_events, l);
    return l;
}

// A mapped 32-bit float mono DSP port.
void *fa_filter_add_port(struct pw_filter *filter, bool input, const char *name, const char *channel) {
    struct pw_properties *props = pw_properties_new(PW_KEY_FORMAT_DSP, "32 bit float mono audio", PW_KEY_PORT_NAME,
                                                    name, PW_KEY_AUDIO_CHANNEL, channel, NULL);
    return pw_filter_add_port(filter, input ? PW_DIRECTION_INPUT : PW_DIRECTION_OUTPUT,
                              PW_FILTER_PORT_FLAG_MAP_BUFFERS, sizeof(int), props, NULL, 0);
}

// Processing runs on the data thread.
int fa_filter_connect(struct pw_filter *filter) { return pw_filter_connect(filter, PW_FILTER_FLAG_RT_PROCESS, NULL, 0); }

void fa_filter_destroy(struct pw_filter *filter) { pw_filter_destroy(filter); }

struct pw_buffer *fa_filter_dequeue(void *port) { return pw_filter_dequeue_buffer(port); }

void fa_filter_queue(void *port, struct pw_buffer *b) { pw_filter_queue_buffer(port, b); }

// Hands back an output buffer with nothing in it, marked empty. Does nothing for NULL.
void fa_filter_queue_empty(void *port, struct pw_buffer *b) {
    if (!b) return;
    if (b->buffer && b->buffer->n_datas > 0 && b->buffer->datas[0].chunk) {
        struct spa_chunk *c = b->buffer->datas[0].chunk;
        c->offset = 0;
        c->stride = sizeof(float);
        c->size = 0;
        c->flags = SPA_CHUNK_FLAG_EMPTY;
    }
    b->size = 0;
    pw_filter_queue_buffer(port, b);
}

// --- Buffers ---

// The first data plane of a buffer. Returns false when it has no memory or no chunk.
bool fa_buffer_view(struct pw_buffer *b, void **data, uint32_t *offset, uint32_t *size, uint32_t *maxsize,
                    bool *empty) {
    if (!b->buffer || b->buffer->n_datas == 0) return false;
    struct spa_data *d = &b->buffer->datas[0];
    if (!d->data || !d->chunk) return false;
    *data = d->data;
    *offset = d->chunk->offset;
    *size = d->chunk->size;
    *maxsize = d->maxsize;
    *empty = (d->chunk->flags & SPA_CHUNK_FLAG_EMPTY) != 0;
    return true;
}

// Marks `frames` float samples from the start of the first data plane as filled.
void fa_buffer_commit(struct pw_buffer *b, uint32_t frames) {
    struct spa_chunk *c = b->buffer->datas[0].chunk;
    c->offset = 0;
    c->stride = sizeof(float);
    c->size = frames * sizeof(float);
    c->flags = 0;
    b->size = frames;
}

// --- Capture stream ---

static void stream_process(void *data) {
    struct fa_listener *l = data;
    ((void (*)(void *))l->cb[0])(l->data);
}

static void stream_state_changed(void *data, enum pw_stream_state old, enum pw_stream_state state,
                                 const char *error) {
    struct fa_listener *l = data;
    (void)old;
    ((void (*)(void *, int, const char *))l->cb[1])(l->data, state, error);
}

static const struct pw_stream_events stream_events = {
    .version = PW_VERSION_STREAM_EVENTS,
    .state_changed = stream_state_changed,
    .process = stream_process,
};

struct pw_stream *fa_stream_new(struct pw_core *core, const char *name, struct pw_properties *props) {
    return pw_stream_new(core, name, props);
}

struct fa_listener *fa_stream_add_listener(struct pw_stream *stream, void (*process)(void *),
                                           void (*state_changed)(void *, int, const char *), void *data) {
    struct fa_listener *l = listener_new(data, NULL, (void *)process, (void *)state_changed);
    pw_stream_add_listener(stream, &l->hook, &stream_events, l);
    return l;
}

// Connects for capture of interleaved signed 16-bit stereo (FL, FR) at `rate`, processed on the main loop.
int fa_stream_connect_capture_s16(struct pw_stream *stream, uint32_t rate) {
    uint8_t buffer[1024];
    struct spa_pod_builder b = SPA_POD_BUILDER_INIT(buffer, sizeof buffer);
    struct spa_audio_info_raw info = {0};
    info.format = SPA_AUDIO_FORMAT_S16;
    info.rate = rate;
    info.channels = 2;
    info.position[0] = SPA_AUDIO_CHANNEL_FL;
    info.position[1] = SPA_AUDIO_CHANNEL_FR;
    const struct spa_pod *params[1] = {spa_format_audio_raw_build(&b, SPA_PARAM_EnumFormat, &info)};
    return pw_stream_connect(stream, PW_DIRECTION_INPUT, PW_ID_ANY,
                             PW_STREAM_FLAG_AUTOCONNECT | PW_STREAM_FLAG_MAP_BUFFERS, params, 1);
}

void fa_stream_destroy(struct pw_stream *stream) { pw_stream_destroy(stream); }

struct pw_buffer *fa_stream_dequeue(struct pw_stream *stream) { return pw_stream_dequeue_buffer(stream); }

void fa_stream_queue(struct pw_stream *stream, struct pw_buffer *b) { pw_stream_queue_buffer(stream, b); }
