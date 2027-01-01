#include <errno.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#include <pipewire/filter.h>
#include <pipewire/pipewire.h>
#include <spa/pod/builder.h>
#include <spa/utils/keys.h>

#ifdef IDMIX_CAPTURE_TEST
#include <assert.h>
#include <inttypes.h>
#include <math.h>
#include <sys/socket.h>
#include <sys/un.h>

#define TEST_SOURCE "idmix-capture-test-null"
static int test_fd = -1;
#endif

#define BLOCKS 32
#define MAX_FRAMES 8192
#define DSP "32 bit float mono audio"
#define INVALID SPA_ID_INVALID

struct block {
    float samples[2][MAX_FRAMES];
    size_t frames;
    uint64_t missed;
    bool unknown;
};

struct capture;
enum kind { DEVICE, SOURCE, OUTPUT, INPUT };
struct object {
    struct object *next;
    struct capture *capture;
    struct pw_device *device;
    struct spa_hook hook;
    uint32_t id, parent, index;
    enum kind kind;
    bool match;
};

struct capture {
    struct pw_main_loop *main;
    struct pw_loop *loop;
    struct spa_source *wake;
    struct pw_context *context;
    struct pw_core *core;
    struct pw_registry *registry;
    struct pw_node *source;
    struct pw_filter *filter;
    struct pw_link *links[2];
    struct spa_hook core_hook, registry_hook, source_hook, filter_hook, link_hooks[2];
    struct object *objects;
    uint32_t device_id, source_id, filter_id, inputs[2], outputs[2], link_ids[2];
    uint32_t first, rate;
    char clock_name[sizeof(((struct spa_io_clock *)0)->name)];
    void *ports[2];
    unsigned active_links;
    int done;
    bool started;
    char error[256];

    /* The data loop owns the clock and write cursor; the worker owns the read cursor. */
    uint64_t expected, nsec, xrun, missed;
    uint32_t clock_id;
    bool have_clock, unknown;
    _Atomic unsigned write, read;
    _Atomic int clock_status;
    uint64_t last_data;
    struct block blocks[BLOCKS];
};

enum clock_status { NOT_RUNNING, RUNNING, WRONG_RATE, WRONG_CLOCK };

static bool eq(const char *a, const char *b)
{
    return a && b && strcmp(a, b) == 0;
}

static uint32_t id_prop(const struct spa_dict *props, const char *key)
{
    const char *s = spa_dict_lookup(props, key);
    if (!s || *s < '0' || *s > '9')
        return INVALID;
    char *end;
    unsigned long number = strtoul(s, &end, 10);
    return *end == '\0' && number < INVALID ? (uint32_t)number : INVALID;
}

static uint64_t now_ms(void)
{
    struct timespec time;
    clock_gettime(CLOCK_MONOTONIC, &time);
    return (uint64_t)time.tv_sec * 1000 + (uint64_t)time.tv_nsec / 1000000;
}

static void fail(struct capture *c, const char *message, const char *detail)
{
    if (!c->error[0])
        snprintf(c->error, sizeof(c->error), "%s%s%s", message, detail ? ": " : "", detail ? detail : "");
}

static void core_done(void *data, uint32_t id, int seq)
{
    struct capture *c = data;
    if (id == PW_ID_CORE)
        c->done = seq;
}

static void core_error(void *data, uint32_t id, int seq, int res, const char *error)
{
    (void)id; (void)seq; (void)res;
    fail(data, "PipeWire capture failed", error);
}

static const struct pw_core_events core_events = {
    PW_VERSION_CORE_EVENTS, .done = core_done, .error = core_error,
};

static uint32_t find_device(const struct capture *c)
{
    uint32_t device = INVALID;
    for (const struct object *o = c->objects; o; o = o->next) {
        if (o->kind != DEVICE || !o->match)
            continue;
        if (device != INVALID)
            return INVALID;
        device = o->id;
    }
    return device;
}

static void device_info(void *data, const struct pw_device_info *info)
{
    struct object *o = data;
    if (!info->props)
        return;
    const struct spa_dict *p = info->props;
    o->match = eq(spa_dict_lookup(p, PW_KEY_DEVICE_BUS), "usb") &&
               eq(spa_dict_lookup(p, PW_KEY_DEVICE_VENDOR_ID), "0x2708") &&
               eq(spa_dict_lookup(p, PW_KEY_DEVICE_PRODUCT_ID), "0x0015");
    struct capture *c = o->capture;
    if (c->device_id != INVALID && c->device_id != find_device(c))
        fail(c, "PipeWire no longer identifies a unique Audient iD2 MK3", NULL);
}

static const struct pw_device_events device_events = {
    PW_VERSION_DEVICE_EVENTS, .info = device_info,
};

static struct object *remember(struct capture *c, enum kind kind, uint32_t id,
                               uint32_t parent, uint32_t index)
{
    struct object *o = calloc(1, sizeof(*o));
    if (!o) {
        fail(c, "Could not allocate PipeWire discovery state", NULL);
        return NULL;
    }
    *o = (struct object){ .next = c->objects, .capture = c, .id = id,
                          .parent = parent, .index = index, .kind = kind };
    c->objects = o;
    return o;
}

static int output_index(const struct capture *c, const struct spa_dict *props)
{
    if (!eq(spa_dict_lookup(props, PW_KEY_PORT_DIRECTION), "out"))
        return -1;
    const char *channel = spa_dict_lookup(props, PW_KEY_AUDIO_CHANNEL);
    const char *left = c->first == 0 ? "AUX0" : "AUX10";
    const char *right = c->first == 0 ? "AUX1" : "AUX11";
    int index = eq(channel, left) ? 0 : eq(channel, right) ? 1 : -1;
    if (index < 0)
        return -1;
    bool monitor = eq(spa_dict_lookup(props, PW_KEY_PORT_MONITOR), "true");
#ifdef IDMIX_CAPTURE_TEST
    if (test_fd >= 0)
        return monitor ? index : -1;
#endif
    /* ALSA ACP's Pro Audio channel map is PA_CHANNEL_MAP_AUX in PCM order. */
    return !monitor && id_prop(props, PW_KEY_PORT_ID) == c->first + (uint32_t)index ? index : -1;
}

static void registry_global(void *data, uint32_t id, uint32_t permissions, const char *type,
                            uint32_t version, const struct spa_dict *props)
{
    struct capture *c = data;
    (void)permissions;
    if (!props || c->error[0])
        return;

    if (eq(type, PW_TYPE_INTERFACE_Device)) {
#ifdef IDMIX_CAPTURE_TEST
        if (test_fd >= 0)
            return;
#endif
        const char *api = spa_dict_lookup(props, PW_KEY_DEVICE_API);
        if (!eq(api, "alsa") && !eq(api, "alsa:acp"))
            return;
        struct object *o = remember(c, DEVICE, id, INVALID, INVALID);
        if (!o)
            return;
        o->device = pw_registry_bind(c->registry, id, type, SPA_MIN(version, (uint32_t)PW_VERSION_DEVICE), 0);
        if (!o->device || pw_device_add_listener(o->device, &o->hook, &device_events, o) < 0)
            fail(c, "Could not inspect a PipeWire ALSA device", NULL);
    } else if (eq(type, PW_TYPE_INTERFACE_Node)) {
        uint32_t parent = id_prop(props, PW_KEY_DEVICE_ID);
        const char *media_class = spa_dict_lookup(props, PW_KEY_MEDIA_CLASS);
#ifdef IDMIX_CAPTURE_TEST
        if (test_fd >= 0) {
            if ((eq(media_class, "Audio/Sink") || eq(media_class, "Audio/Source/Virtual")) &&
                eq(spa_dict_lookup(props, PW_KEY_NODE_NAME), TEST_SOURCE))
                remember(c, SOURCE, id, INVALID, INVALID);
            return;
        }
#endif
        if (parent != INVALID && eq(media_class, "Audio/Source"))
            remember(c, SOURCE, id, parent, INVALID);
    } else if (eq(type, PW_TYPE_INTERFACE_Port)) {
        uint32_t parent = id_prop(props, PW_KEY_NODE_ID);
        if (!eq(spa_dict_lookup(props, PW_KEY_FORMAT_DSP), DSP) || parent == INVALID)
            return;
        int output = output_index(c, props);
        uint32_t index = id_prop(props, PW_KEY_PORT_ID);
        if (output >= 0)
            remember(c, OUTPUT, id, parent, (uint32_t)output);
        else if (eq(spa_dict_lookup(props, PW_KEY_PORT_DIRECTION), "in") && index < 2 &&
                 eq(spa_dict_lookup(props, PW_KEY_PORT_NAME), index ? "idmix-right" : "idmix-left"))
            remember(c, INPUT, id, parent, index);
    } else if (eq(type, PW_TYPE_INTERFACE_Link) &&
               id_prop(props, PW_KEY_LINK_INPUT_NODE) != INVALID &&
               id_prop(props, PW_KEY_LINK_INPUT_NODE) == c->filter_id) {
        uint32_t input = id_prop(props, PW_KEY_LINK_INPUT_PORT);
        uint32_t output = id_prop(props, PW_KEY_LINK_OUTPUT_PORT);
        if (id_prop(props, PW_KEY_LINK_OUTPUT_NODE) != c->source_id ||
            !((input == c->inputs[0] && output == c->outputs[0] && c->links[0]) ||
              (input == c->inputs[1] && output == c->outputs[1] && c->links[1])))
            fail(c, "An unexpected link was made to the capture filter", NULL);
    }
}

static void forget(struct object *o)
{
    if (o->device)
        pw_proxy_destroy((struct pw_proxy *)o->device);
    free(o);
}

static void registry_remove(void *data, uint32_t id)
{
    struct capture *c = data;
    if (id == c->device_id || id == c->source_id || id == c->filter_id ||
        id == c->outputs[0] || id == c->outputs[1] || id == c->inputs[0] || id == c->inputs[1] ||
        id == c->link_ids[0] || id == c->link_ids[1])
        fail(c, "PipeWire capture device or ports changed", NULL);
    for (struct object **p = &c->objects; *p; p = &(*p)->next) {
        struct object *o = *p;
        if (o->id == id) {
            *p = o->next;
            forget(o);
            break;
        }
    }
}

static const struct pw_registry_events registry_events = {
    PW_VERSION_REGISTRY_EVENTS, .global = registry_global, .global_remove = registry_remove,
};

static bool pair(const struct capture *c, enum kind kind, uint32_t parent, uint32_t result[2])
{
    result[0] = result[1] = INVALID;
    for (const struct object *o = c->objects; o; o = o->next) {
        if (o->parent != parent || o->kind != kind)
            continue;
        if (result[o->index] != INVALID)
            return false;
        result[o->index] = o->id;
    }
    return result[0] != INVALID && result[1] != INVALID;
}

static void source_info(void *data, const struct pw_node_info *info)
{
    struct capture *c = data;
#ifdef IDMIX_CAPTURE_TEST
    if (test_fd >= 0)
        return;
#endif
    if (info->props) {
        const struct spa_dict *p = info->props;
        uint32_t card = id_prop(p, SPA_KEY_API_ALSA_PCM_CARD);
        const char *name = spa_dict_lookup(p, "clock.name");
        char default_clock[32];
        /* ALSA's default clock name is derived from the PCM card, not exported as a node property. */
        if (!name && card != INVALID) {
            snprintf(default_clock, sizeof(default_clock), "api.alsa.c-%u", card);
            name = default_clock;
        }
        if (!eq(spa_dict_lookup(p, SPA_KEY_API_ALSA_PCM_STREAM), "capture") ||
            !eq(spa_dict_lookup(p, "device.profile.pro"), "true") ||
            !name || !*name || strlen(name) >= sizeof(c->clock_name)) {
            fail(c, "The selected source is not an iD2 ALSA Pro Audio capture node", NULL);
        } else if (!c->clock_name[0]) {
            strcpy(c->clock_name, name);
        } else if (!eq(c->clock_name, name)) {
            fail(c, "The iD2 PipeWire source clock changed", NULL);
        }
    }
    if (info->state == PW_NODE_STATE_ERROR)
        fail(c, "The iD2 PipeWire source failed", info->error);
}

static const struct pw_node_events source_events = {
    PW_VERSION_NODE_EVENTS, .info = source_info,
};

static void link_info(void *data, const struct pw_link_info *info)
{
    struct capture *c = data;
    unsigned i = info->input_port_id == c->inputs[1] ? 1 : 0;
    if (info->output_node_id != c->source_id || info->input_node_id != c->filter_id ||
        info->output_port_id != c->outputs[i] || info->input_port_id != c->inputs[i]) {
        fail(c, "PipeWire did not link the requested capture ports", NULL);
    } else if (info->state < PW_LINK_STATE_INIT) {
        fail(c, "PipeWire capture link failed", info->error);
    } else {
        c->link_ids[i] = info->id;
        if (info->state == PW_LINK_STATE_ACTIVE)
            c->active_links |= 1u << i;
        else
            c->active_links &= ~(1u << i);
    }
}

static const struct pw_link_events link_events = {
    PW_VERSION_LINK_EVENTS, .info = link_info,
};

static struct pw_link *link_port(struct capture *c, unsigned i)
{
    char src[16], dst[16], out[16], in[16];
    snprintf(src, sizeof(src), "%u", c->source_id);
    snprintf(dst, sizeof(dst), "%u", c->filter_id);
    snprintf(out, sizeof(out), "%u", c->outputs[i]);
    snprintf(in, sizeof(in), "%u", c->inputs[i]);
    struct pw_properties *props = pw_properties_new(
        PW_KEY_LINK_OUTPUT_NODE, src, PW_KEY_LINK_OUTPUT_PORT, out,
        PW_KEY_LINK_INPUT_NODE, dst, PW_KEY_LINK_INPUT_PORT, in, NULL);
    if (!props)
        return NULL;
    struct pw_link *link = pw_core_create_object(c->core, "link-factory", PW_TYPE_INTERFACE_Link,
                                                PW_VERSION_LINK, &props->dict, 0);
    pw_properties_free(props);
    return link;
}

static void filter_state(void *data, enum pw_filter_state old, enum pw_filter_state state, const char *error)
{
    struct capture *c = data;
    (void)old;
    if (state == PW_FILTER_STATE_ERROR || (c->started && state == PW_FILTER_STATE_UNCONNECTED))
        fail(c, "PipeWire capture filter failed", error);
}

static void wake_event(void *data, uint64_t count)
{
    (void)data; (void)count;
}

static uint64_t capture_gap(struct capture *c, const struct spa_io_clock *clock)
{
    uint64_t missed = 0;
    bool reset = false;
#ifdef SPA_IO_CLOCK_FLAG_DISCONT
    reset = (clock->flags & SPA_IO_CLOCK_FLAG_DISCONT) != 0;
#endif
    if (c->have_clock) {
        if (clock->id != c->clock_id || clock->nsec <= c->nsec || clock->position < c->expected)
            reset = true;
        if (!reset)
            missed = clock->position - c->expected;
        /* The xrun counter is an estimate and can overlap a cursor gap. */
        if (clock->xrun != c->xrun)
            c->unknown = true;
    }
#ifdef SPA_IO_CLOCK_FLAG_XRUN_RECOVER
    c->unknown |= (clock->flags & SPA_IO_CLOCK_FLAG_XRUN_RECOVER) != 0;
#endif
    c->unknown |= reset;
    c->clock_id = clock->id;
    c->nsec = clock->nsec;
    c->xrun = clock->xrun;
    c->have_clock = clock->duration <= UINT64_MAX - clock->position;
    c->expected = clock->position + clock->duration;
    c->unknown |= !c->have_clock;
    return missed;
}

static void add_missed(struct capture *c, uint64_t n)
{
    if (UINT64_MAX - c->missed < n) {
        c->missed = UINT64_MAX;
        c->unknown = true;
    } else {
        c->missed += n;
    }
}

static const void *samples(struct capture *c, const struct pw_buffer *buffer, uint64_t frames)
{
    if (!buffer || !buffer->buffer || buffer->buffer->n_datas != 1)
        return NULL;
    const struct spa_buffer *b = buffer->buffer;
    const struct spa_meta_header *header = spa_buffer_find_meta_data(b, SPA_META_Header, sizeof(*header));
    if (header) {
        c->unknown |= (header->flags & SPA_META_HEADER_FLAG_DISCONT) != 0;
        if (header->flags & (SPA_META_HEADER_FLAG_CORRUPTED | SPA_META_HEADER_FLAG_GAP))
            return NULL;
    }
    const struct spa_data *d = b->datas;
    const struct spa_chunk *chunk = d->chunk;
    if (!d->data || !d->maxsize || !chunk ||
        chunk->flags & (SPA_CHUNK_FLAG_CORRUPTED | SPA_CHUNK_FLAG_EMPTY) ||
        (chunk->stride != 0 && chunk->stride != sizeof(float)) ||
        chunk->size != frames * sizeof(float))
        return NULL;
    uint32_t offset = chunk->offset % d->maxsize;
    return chunk->size <= d->maxsize - offset ? (const char *)d->data + offset : NULL;
}

static void process(void *data, struct spa_io_position *position)
{
    struct capture *c = data;
    struct pw_buffer *buffers[2] = { pw_filter_dequeue_buffer(c->ports[0]), pw_filter_dequeue_buffer(c->ports[1]) };
    if (!position || !position->clock.duration) {
        c->unknown = true;
        goto recycle;
    }

    const struct spa_io_clock *clock = &position->clock;
    int status = atomic_load_explicit(&c->clock_status, memory_order_relaxed);
    if (status == WRONG_RATE || status == WRONG_CLOCK)
        goto recycle;
    if (!clock->rate.num || clock->rate.denom != (uint64_t)c->rate * clock->rate.num)
        status = WRONG_RATE;
    else if (c->clock_name[0] && strncmp(clock->name, c->clock_name, sizeof(clock->name)) != 0)
        status = WRONG_CLOCK;
    else
        status = RUNNING;
    atomic_store_explicit(&c->clock_status, status, memory_order_release);
    if (status != RUNNING) {
        pw_loop_signal_event(c->loop, c->wake);
        goto recycle;
    }
    add_missed(c, capture_gap(c, clock));

    unsigned w = atomic_load_explicit(&c->write, memory_order_relaxed);
    unsigned r = atomic_load_explicit(&c->read, memory_order_acquire);
    uint64_t n = clock->duration;
    if (w - r == BLOCKS) {
        /* shortcut: drop whole cycles if the worker falls behind; enlarge the ring only if measured. */
        add_missed(c, n);
    } else {
        struct block *block = &c->blocks[w % BLOCKS];
        const void *left = n <= MAX_FRAMES ? samples(c, buffers[0], n) : NULL;
        const void *right = n <= MAX_FRAMES ? samples(c, buffers[1], n) : NULL;
        if (left && right) {
            memcpy(block->samples[0], left, n * sizeof(float));
            memcpy(block->samples[1], right, n * sizeof(float));
            block->frames = n;
        } else {
            add_missed(c, n);
            block->frames = 0;
        }
        block->missed = c->missed;
        block->unknown = c->unknown;
        c->missed = 0;
        c->unknown = false;
        atomic_store_explicit(&c->write, w + 1, memory_order_release);
        pw_loop_signal_event(c->loop, c->wake);
    }

recycle:
    for (unsigned i = 0; i < 2; i++)
        if (buffers[i])
            pw_filter_queue_buffer(c->ports[i], buffers[i]);
}

static const struct pw_filter_events filter_events = {
    PW_VERSION_FILTER_EVENTS, .state_changed = filter_state, .process = process,
};

static void iterate(struct capture *c, int timeout)
{
    int result = pw_loop_iterate(c->loop, timeout);
    if (result < 0 && result != -EINTR)
        fail(c, "Could not read the PipeWire graph", strerror(-result));
}

static bool sync_core(struct capture *c, uint64_t deadline)
{
    int seq = pw_core_sync(c->core, PW_ID_CORE, 0);
    while (seq >= 0 && c->done != seq && !c->error[0] && now_ms() < deadline)
        iterate(c, 20);
    if (seq < 0 || seq != c->done)
        fail(c, "Timed out reading the PipeWire graph", NULL);
    return !c->error[0];
}

static bool check_clock(struct capture *c)
{
    switch (atomic_load_explicit(&c->clock_status, memory_order_acquire)) {
    case WRONG_RATE:
        fail(c, "The PipeWire graph rate does not match the iD2 native rate", NULL);
        break;
    case WRONG_CLOCK:
        fail(c, "The PipeWire graph is not clocked by the iD2", NULL);
        break;
    case RUNNING:
        return true;
    }
    return false;
}

static bool setup(struct capture *c)
{
    uint64_t deadline = now_ms() + 1500;
    c->context = pw_context_new(c->loop, NULL, 0);
    if (c->context) {
#ifdef IDMIX_CAPTURE_TEST
        if (test_fd >= 0)
            c->core = pw_context_connect_fd(c->context, test_fd, NULL, 0);
#else
        c->core = pw_context_connect(c->context, NULL, 0);
#endif
    }
    if (!c->core) {
        fail(c, "Could not connect to PipeWire", strerror(errno));
        return false;
    }
    pw_core_add_listener(c->core, &c->core_hook, &core_events, c);
    c->registry = pw_core_get_registry(c->core, PW_VERSION_REGISTRY, 0);
    if (!c->registry) {
        fail(c, "Could not read the PipeWire registry", NULL);
        return false;
    }
    pw_registry_add_listener(c->registry, &c->registry_hook, &registry_events, c);
    if (!sync_core(c, deadline) || !sync_core(c, deadline))
        return false;
#ifdef IDMIX_CAPTURE_TEST
    bool synthetic = test_fd >= 0;
#else
    const bool synthetic = false;
#endif
    if (!synthetic) {
        c->device_id = find_device(c);
        if (c->device_id == INVALID) {
            fail(c, "PipeWire must expose exactly one USB Audient iD2 MK3", NULL);
            return false;
        }
    }
    for (struct object *o = c->objects; o; o = o->next) {
        uint32_t candidate[2];
        if (o->kind != SOURCE || o->parent != c->device_id || !pair(c, OUTPUT, o->id, candidate))
            continue;
        if (c->source_id != INVALID) {
            fail(c, "More than one iD2 PipeWire source exposes the requested pair", NULL);
            return false;
        }
        c->source_id = o->id;
        memcpy(c->outputs, candidate, sizeof(candidate));
    }
    if (c->source_id == INVALID) {
        fail(c, synthetic ? "The test null source does not expose its AUX0/AUX1 monitor" :
             "The current iD2 PipeWire profile does not expose this input pair; use Pro Audio", NULL);
        return false;
    }
    if (!synthetic) {
        c->source = pw_registry_bind(c->registry, c->source_id, PW_TYPE_INTERFACE_Node, PW_VERSION_NODE, 0);
        if (!c->source || pw_node_add_listener(c->source, &c->source_hook, &source_events, c) < 0) {
            fail(c, "Could not inspect the PipeWire source", NULL);
            return false;
        }
        if (!sync_core(c, deadline))
            return false;
        if (!c->clock_name[0]) {
            fail(c, "Could not verify the iD2 PipeWire source properties", NULL);
            return false;
        }
    }

    c->wake = pw_loop_add_event(c->loop, wake_event, NULL);
    struct pw_properties *props = pw_properties_new(
        PW_KEY_NODE_NAME, "idmix-analysis", PW_KEY_MEDIA_CLASS, "Stream/Input/Audio",
        PW_KEY_NODE_AUTOCONNECT, "false", PW_KEY_NODE_DONT_RECONNECT, "true",
        PW_KEY_NODE_EXCLUSIVE, "true", "node.dont-move", "true", NULL);
    if (!c->wake || !props) {
        pw_properties_free(props);
        goto filter_error;
    }
    c->filter = pw_filter_new(c->core, "idmix analysis", props);
    if (!c->filter)
        goto filter_error;
    pw_filter_add_listener(c->filter, &c->filter_hook, &filter_events, c);
    for (unsigned i = 0; i < 2; i++) {
        uint8_t bytes[128];
        struct spa_pod_builder builder = SPA_POD_BUILDER_INIT(bytes, sizeof(bytes));
        const struct spa_pod *meta = spa_pod_builder_add_object(&builder,
            SPA_TYPE_OBJECT_ParamMeta, SPA_PARAM_Meta,
            SPA_PARAM_META_type, SPA_POD_Id(SPA_META_Header),
            SPA_PARAM_META_size, SPA_POD_Int(sizeof(struct spa_meta_header)));
        props = pw_properties_new(PW_KEY_FORMAT_DSP, DSP,
                                  PW_KEY_PORT_NAME, i ? "idmix-right" : "idmix-left", NULL);
        if (!props)
            goto filter_error;
        c->ports[i] = pw_filter_add_port(c->filter, PW_DIRECTION_INPUT, PW_FILTER_PORT_FLAG_MAP_BUFFERS,
                                         0, props, &meta, 1);
        if (!c->ports[i])
            goto filter_error;
    }
    if (pw_filter_connect(c->filter, PW_FILTER_FLAG_RT_PROCESS | PW_FILTER_FLAG_INACTIVE, NULL, 0) < 0)
        goto filter_error;
    while (!c->error[0] && now_ms() < deadline) {
        c->filter_id = pw_filter_get_node_id(c->filter);
        if (c->filter_id != INVALID && pair(c, INPUT, c->filter_id, c->inputs))
            break;
        iterate(c, 20);
    }
    if (c->filter_id == INVALID || c->inputs[0] == INVALID || c->inputs[1] == INVALID || c->error[0])
        goto filter_error;
    for (unsigned i = 0; i < 2; i++) {
        c->links[i] = link_port(c, i);
        if (!c->links[i] || pw_link_add_listener(c->links[i], &c->link_hooks[i], &link_events, c) < 0) {
            fail(c, "Could not create the explicit PipeWire capture links", NULL);
            return false;
        }
    }
    if (!sync_core(c, deadline))
        return false;
    if (pw_filter_set_active(c->filter, true) < 0)
        goto filter_error;
    while (!c->error[0] && now_ms() < deadline) {
        if (check_clock(c) && c->active_links == 3) {
            c->started = true;
            c->last_data = now_ms();
            return true;
        }
        iterate(c, 20);
    }
    fail(c, "Could not verify the running iD2 PipeWire links and native-rate graph clock", NULL);
    return false;

filter_error:
    fail(c, "Could not set up the PipeWire input filter", NULL);
    return false;
}

void idmix_capture_close(struct capture *c)
{
    for (unsigned i = 0; i < 2; i++)
        if (c->links[i])
            pw_proxy_destroy((struct pw_proxy *)c->links[i]);
    if (c->filter)
        pw_filter_destroy(c->filter);
    if (c->wake)
        pw_loop_destroy_source(c->loop, c->wake);
    while (c->objects) {
        struct object *head = c->objects;
        c->objects = head->next;
        forget(head);
    }
    if (c->source)
        pw_proxy_destroy((struct pw_proxy *)c->source);
    if (c->registry)
        pw_proxy_destroy((struct pw_proxy *)c->registry);
    if (c->core)
        pw_core_disconnect(c->core);
    if (c->context)
        pw_context_destroy(c->context);
    if (c->main) {
        pw_loop_leave(c->loop);
        pw_main_loop_destroy(c->main);
    }
    pw_deinit();
    free(c);
}

struct capture *idmix_capture_open(uint32_t first, uint32_t rate, char *error, size_t error_size)
{
    if ((first != 0 && first != 10) || !rate) {
        snprintf(error, error_size, "Invalid iD2 analysis input pair or sample rate");
        return NULL;
    }
    struct capture *c = calloc(1, sizeof(*c));
    if (!c) {
        snprintf(error, error_size, "Could not allocate PipeWire capture buffers");
        return NULL;
    }
    c->first = first;
    c->rate = rate;
    c->device_id = c->source_id = c->filter_id = INVALID;
    c->inputs[0] = c->inputs[1] = c->outputs[0] = c->outputs[1] = INVALID;
    c->link_ids[0] = c->link_ids[1] = INVALID;
    atomic_init(&c->write, 0);
    atomic_init(&c->read, 0);
    atomic_init(&c->clock_status, NOT_RUNNING);
    pw_init(NULL, NULL);
    c->main = pw_main_loop_new(NULL);
    if (c->main) {
        c->loop = pw_main_loop_get_loop(c->main);
        pw_loop_enter(c->loop);
        if (setup(c))
            return c;
    }
    snprintf(error, error_size, "%s", c->error[0] ? c->error : "Could not start the PipeWire capture loop");
    idmix_capture_close(c);
    return NULL;
}

int idmix_capture_poll(struct capture *c, char *error, size_t error_size)
{
    unsigned r = atomic_load_explicit(&c->read, memory_order_relaxed);
    unsigned w = atomic_load_explicit(&c->write, memory_order_acquire);
    iterate(c, r == w ? 20 : 0);
    check_clock(c);
    w = atomic_load_explicit(&c->write, memory_order_acquire);
    uint64_t time = now_ms();
    if (w != r)
        c->last_data = time;
    if (c->active_links != 3 || time - c->last_data > 1000)
        fail(c, "The iD2 PipeWire capture stopped", NULL);
    if (!c->error[0])
        return (int)(w - r);
    snprintf(error, error_size, "%s", c->error);
    return -1;
}

size_t idmix_capture_peek(const struct capture *c, const float **left, const float **right,
                          uint64_t *missed, bool *unknown)
{
    const struct block *block = &c->blocks[atomic_load_explicit(&c->read, memory_order_relaxed) % BLOCKS];
    *left = block->samples[0];
    *right = block->samples[1];
    *missed = block->missed;
    *unknown = block->unknown;
    return block->frames;
}

void idmix_capture_release(struct capture *c)
{
    unsigned cursor = atomic_load_explicit(&c->read, memory_order_relaxed);
    atomic_store_explicit(&c->read, cursor + 1, memory_order_release);
}

#ifdef IDMIX_CAPTURE_TEST
static void test_clock_and_ports(void)
{
    struct capture *c = calloc(1, sizeof(*c));
    assert(c);
    struct spa_io_clock clock = { .id = 4, .position = 480, .duration = 128, .nsec = 10000000 };
    assert(capture_gap(c, &clock) == 0 && !c->unknown);
    clock.position += 128;
    clock.nsec += 2666667;
    assert(capture_gap(c, &clock) == 0 && !c->unknown);
    clock.position += 256;
    clock.nsec += 5333333;
    assert(capture_gap(c, &clock) == 128 && !c->unknown);
    clock.position += 128;
    clock.nsec += 2666667;
    clock.xrun = 20;
    assert(capture_gap(c, &clock) == 0 && c->unknown);
    c->unknown = false;
    clock.position = 0;
    clock.id++;
    clock.nsec += 2666667;
    assert(capture_gap(c, &clock) == 0 && c->unknown);

    c->first = 10;
    struct spa_dict_item items[] = {
        SPA_DICT_ITEM_INIT(PW_KEY_PORT_DIRECTION, "out"),
        SPA_DICT_ITEM_INIT(PW_KEY_AUDIO_CHANNEL, "AUX11"),
        SPA_DICT_ITEM_INIT(PW_KEY_PORT_ID, "11"),
        SPA_DICT_ITEM_INIT(PW_KEY_PORT_MONITOR, "false"),
    };
    struct spa_dict props = SPA_DICT_INIT_ARRAY(items);
    assert(output_index(c, &props) == 1);
    items[2].value = "10";
    assert(output_index(c, &props) == -1);
    items[2].value = "11";
    items[3].value = "true";
    assert(output_index(c, &props) == -1);

    float audio[] = {99.0f, 0.25f, 0.5f};
    struct spa_chunk chunk = { .offset = sizeof(float), .size = 2 * sizeof(float), .stride = sizeof(float) };
    struct spa_data plane = { .data = audio, .maxsize = sizeof(audio), .chunk = &chunk };
    struct spa_buffer spa_buffer = { .n_datas = 1, .datas = &plane };
    struct pw_buffer buffer = { .buffer = &spa_buffer };
    assert(samples(c, &buffer, 2) == audio + 1);
    assert(samples(c, NULL, 2) == NULL);
    assert(samples(c, &buffer, 3) == NULL);
    chunk.flags = SPA_CHUNK_FLAG_CORRUPTED;
    assert(samples(c, &buffer, 2) == NULL);
    chunk.flags = 0;
    chunk.offset += sizeof(float);
    assert(samples(c, &buffer, 2) == NULL);
    free(c);
}

int main(int argc, char **argv)
{
    test_clock_and_ports();
    if (argc == 1)
        return 0;
    struct sockaddr_un address = { .sun_family = AF_UNIX };
    if ((argc != 2 && argc != 4) || argv[1][0] != '/' || strlen(argv[1]) >= sizeof(address.sun_path)) {
        fprintf(stderr, "usage: %s [/absolute/private/socket [expected-left-peak expected-right-peak]]\n", argv[0]);
        return 2;
    }
    strcpy(address.sun_path, argv[1]);
    test_fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (test_fd < 0 || connect(test_fd, (const struct sockaddr *)&address, sizeof(address)) < 0) {
        perror("connect to explicit test socket");
        return 1;
    }
    char error[256];
    struct capture *c = idmix_capture_open(0, 48000, error, sizeof(error));
    if (!c) {
        fprintf(stderr, "%s\n", error);
        return 1;
    }

    uint64_t frames = 0, missed = 0, unknown = 0;
    float peak[2] = {0};
    const uint64_t deadline = now_ms() + 2000;
    int count = 0;
    while (now_ms() < deadline && (count = idmix_capture_poll(c, error, sizeof(error))) >= 0) {
        for (int i = 0; i < count; i++) {
            const float *samples[2];
            uint64_t lost;
            bool discontinuity;
            size_t n = idmix_capture_peek(c, &samples[0], &samples[1], &lost, &discontinuity);
            for (unsigned i = 0; i < 2; i++)
                for (size_t j = 0; j < n; j++)
                    peak[i] = fmaxf(peak[i], fabsf(samples[i][j]));
            frames += n;
            missed += lost;
            unknown += discontinuity;
            idmix_capture_release(c);
        }
    }
    idmix_capture_close(c);
    if (count < 0) {
        fprintf(stderr, "%s\n", error);
        return 1;
    }
    printf("frames=%" PRIu64 " missed=%" PRIu64 " unknown=%" PRIu64 " peak=%.5f/%.5f\n",
           frames, missed, unknown, peak[0], peak[1]);
    return !frames || (argc == 4 && (fabsf(peak[0] - strtof(argv[2], NULL)) > 0.02f ||
                                    fabsf(peak[1] - strtof(argv[3], NULL)) > 0.02f));
}
#endif
