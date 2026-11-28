/* Native audio plugin for tests/projects/audiospatializer.
 * Implements Unity's Native Audio Plugin SDK (AudioPluginInterface.h, API 0x010403):
 *   - ProbeSpatializer (IsSpatializer)
 *   - ProbeSpatializerAttn (IsSpatializer | AppliesDistanceAttenuation + distanceattenuationcallback)
 *   - ProbeAmbisonic (IsAmbisonicDecoder | UseOutputChannelCount)
 *   - ProbePlainEffect (plain effect, neither spatializer nor ambisonic)
 * When compiled with -DEXTRA_SPATIALIZER_NAME='"Name"', exports only that one spatializer and
 * probe_extra_ping(), for the discovery controls: which libraries (by file name and "Load on
 * startup") register their effects at startup, and after a script's first call into them.
 */
#include <math.h>
#include <pthread.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#define UNITY_AUDIO_PLUGIN_API_VERSION 0x010403
#define UNITY_AUDIODSP_OK 0
#define UNITY_AUDIODSP_ERR_UNSUPPORTED 1

#if defined(_WIN32)
#define EXPORT_API __declspec(dllexport)
#else
#define EXPORT_API __attribute__((visibility("default")))
#endif

typedef uint32_t UInt32;
typedef uint64_t UInt64;
typedef int UNITY_AUDIODSP_RESULT;

struct UnityAudioEffectState;

typedef UNITY_AUDIODSP_RESULT (*UnityAudioEffect_CreateCallback)(struct UnityAudioEffectState* state);
typedef UNITY_AUDIODSP_RESULT (*UnityAudioEffect_ReleaseCallback)(struct UnityAudioEffectState* state);
typedef UNITY_AUDIODSP_RESULT (*UnityAudioEffect_ResetCallback)(struct UnityAudioEffectState* state);
typedef UNITY_AUDIODSP_RESULT (*UnityAudioEffect_ProcessCallback)(struct UnityAudioEffectState* state, float* inbuffer, float* outbuffer, unsigned int length, int inchannels, int outchannels);
typedef UNITY_AUDIODSP_RESULT (*UnityAudioEffect_SetPositionCallback)(struct UnityAudioEffectState* state, unsigned int pos);
typedef UNITY_AUDIODSP_RESULT (*UnityAudioEffect_SetFloatParameterCallback)(struct UnityAudioEffectState* state, int index, float value);
typedef UNITY_AUDIODSP_RESULT (*UnityAudioEffect_GetFloatParameterCallback)(struct UnityAudioEffectState* state, int index, float* value, char* valuestr);
typedef UNITY_AUDIODSP_RESULT (*UnityAudioEffect_GetFloatBufferCallback)(struct UnityAudioEffectState* state, const char* name, float* buffer, int numsamples);
typedef UNITY_AUDIODSP_RESULT (*UnityAudioEffect_DistanceAttenuationCallback)(struct UnityAudioEffectState* state, float distanceIn, float attenuationIn, float* attenuationOut);

enum {
    Flag_IsSideChainTarget          = 1 << 0,
    Flag_IsSpatializer              = 1 << 1,
    Flag_IsAmbisonicDecoder         = 1 << 2,
    Flag_AppliesDistanceAttenuation = 1 << 3,
    Flag_NeedsSpatializerData       = 1 << 4,
    Flag_UseOutputChannelCount      = 1 << 5
};

typedef struct UnityAudioSpatializerData {
    float listenermatrix[16];
    float sourcematrix[16];
    float spatialblend;
    float reverbzonemix;
    float spread;
    float stereopan;
    UnityAudioEffect_DistanceAttenuationCallback distanceattenuationcallback;
    float minDistance;
    float maxDistance;
} UnityAudioSpatializerData;

typedef struct UnityAudioAmbisonicData {
    float listenermatrix[16];
    float sourcematrix[16];
    float spatialblend;
    float reverbzonemix;
    float spread;
    float stereopan;
    UnityAudioEffect_DistanceAttenuationCallback distanceattenuationcallback;
    int ambisonicOutChannels;
    float volume;
} UnityAudioAmbisonicData;

typedef struct UnityAudioEffectState {
    union {
        struct {
            UInt32 structsize;
            UInt32 samplerate;
            UInt64 currdsptick;
            UInt64 prevdsptick;
            float* sidechainbuffer;
            void* effectdata;
            UInt32 flags;
            void* internal;
            UnityAudioSpatializerData* spatializerdata;
            UInt32 dspbuffersize;
            UInt32 hostapiversion;
            UnityAudioAmbisonicData* ambisonicdata;
        };
        unsigned char pad[80];
    };
} UnityAudioEffectState;

typedef struct UnityAudioParameterDefinition {
    char name[16];
    char unit[16];
    const char* description;
    float min;
    float max;
    float defaultval;
    float displayscale;
    float displayexponent;
} UnityAudioParameterDefinition;

typedef struct UnityAudioEffectDefinition {
    UInt32 structsize;
    UInt32 paramstructsize;
    UInt32 apiversion;
    UInt32 pluginversion;
    UInt32 channels;
    UInt32 numparameters;
    UInt64 flags;
    char name[32];
    UnityAudioEffect_CreateCallback create;
    UnityAudioEffect_ReleaseCallback release;
    UnityAudioEffect_ResetCallback reset;
    UnityAudioEffect_ProcessCallback process;
    UnityAudioEffect_SetPositionCallback setposition;
    UnityAudioParameterDefinition* paramdefs;
    UnityAudioEffect_SetFloatParameterCallback setfloatparameter;
    UnityAudioEffect_GetFloatParameterCallback getfloatparameter;
    UnityAudioEffect_GetFloatBufferCallback getfloatbuffer;
} UnityAudioEffectDefinition;

typedef struct ProbeStats {
    int creates;
    int releases;
    int resets;
    int process_calls;
    int set_calls;
    int get_calls;
    int attn_calls;
    uint32_t structsize;
    uint32_t samplerate;
    uint32_t dspbuffersize;
    uint32_t hostapiversion;
    uint32_t state_flags;
    int inchannels;
    int outchannels;
    uint32_t length;
    int has_spatializerdata;
    int has_ambisonicdata;
    int ambisonic_out_channels;
    float listenermatrix[16];
    float sourcematrix[16];
    float spatialblend;
    float reverbzonemix;
    float spread;
    float stereopan;
    float minDistance;
    float maxDistance;
    float volume;
    float attn_distance_in;
    float attn_in;
    float in_ch_max[4];
    float last_param0;
    float last_param1;
} ProbeStats;

typedef struct EffectInstance {
    float p[2];
    int kind; /* 0 = spat, 1 = attn, 2 = ambi, 3 = plain */
} EffectInstance;

#ifndef EXTRA_SPATIALIZER_NAME

static pthread_mutex_t g_mutex = PTHREAD_MUTEX_INITIALIZER;
static ProbeStats g_stats[3]; /* 0 = spat, 1 = attn, 2 = ambi */

static void record_common(ProbeStats* st, UnityAudioEffectState* state) {
    st->structsize = state->structsize;
    st->samplerate = state->samplerate;
    st->dspbuffersize = state->dspbuffersize;
    st->hostapiversion = state->hostapiversion;
    st->state_flags = state->flags;
    st->has_spatializerdata = state->spatializerdata != NULL ? 1 : 0;
    st->has_ambisonicdata = state->ambisonicdata != NULL ? 1 : 0;
}

static UNITY_AUDIODSP_RESULT attn_distance_cb(UnityAudioEffectState* state, float distanceIn, float attenuationIn, float* attenuationOut) {
    EffectInstance* inst = (EffectInstance*)state->effectdata;
    float scale = inst ? inst->p[0] : 0.4f;
    pthread_mutex_lock(&g_mutex);
    g_stats[1].attn_calls++;
    g_stats[1].attn_distance_in = distanceIn;
    g_stats[1].attn_in = attenuationIn;
    pthread_mutex_unlock(&g_mutex);
    if (attenuationOut) {
        *attenuationOut = scale * attenuationIn;
    }
    return UNITY_AUDIODSP_OK;
}

static UNITY_AUDIODSP_RESULT make_instance(UnityAudioEffectState* state, int kind, float d0, float d1) {
    EffectInstance* inst = (EffectInstance*)calloc(1, sizeof(EffectInstance));
    if (!inst) return UNITY_AUDIODSP_ERR_UNSUPPORTED;
    inst->p[0] = d0;
    inst->p[1] = d1;
    inst->kind = kind;
    state->effectdata = inst;
    if (kind == 1 && state->spatializerdata != NULL) {
        state->spatializerdata->distanceattenuationcallback = attn_distance_cb;
    }
    if (kind >= 0 && kind < 3) {
        pthread_mutex_lock(&g_mutex);
        g_stats[kind].creates++;
        record_common(&g_stats[kind], state);
        pthread_mutex_unlock(&g_mutex);
    }
    return UNITY_AUDIODSP_OK;
}

static UNITY_AUDIODSP_RESULT spat_create(UnityAudioEffectState* s) { return make_instance(s, 0, 0.5f, 0.125f); }
static UNITY_AUDIODSP_RESULT attn_create(UnityAudioEffectState* s) { return make_instance(s, 1, 0.4f, 0.8f); }
static UNITY_AUDIODSP_RESULT ambi_create(UnityAudioEffectState* s) { return make_instance(s, 2, 0.75f, 0.25f); }
static UNITY_AUDIODSP_RESULT plain_create(UnityAudioEffectState* s) { return make_instance(s, 3, 1.0f, 0.0f); }

static UNITY_AUDIODSP_RESULT common_release(UnityAudioEffectState* state) {
    EffectInstance* inst = (EffectInstance*)state->effectdata;
    if (inst) {
        int kind = inst->kind;
        if (kind >= 0 && kind < 3) {
            pthread_mutex_lock(&g_mutex);
            g_stats[kind].releases++;
            pthread_mutex_unlock(&g_mutex);
        }
        free(inst);
        state->effectdata = NULL;
    }
    return UNITY_AUDIODSP_OK;
}

static UNITY_AUDIODSP_RESULT common_reset(UnityAudioEffectState* state) {
    EffectInstance* inst = (EffectInstance*)state->effectdata;
    if (inst && inst->kind >= 0 && inst->kind < 3) {
        pthread_mutex_lock(&g_mutex);
        g_stats[inst->kind].resets++;
        pthread_mutex_unlock(&g_mutex);
    }
    return UNITY_AUDIODSP_OK;
}

static UNITY_AUDIODSP_RESULT common_set_float(UnityAudioEffectState* state, int index, float value) {
    EffectInstance* inst = (EffectInstance*)state->effectdata;
    int maxp = (inst && inst->kind == 3) ? 1 : 2;
    if (!inst || index < 0 || index >= maxp) return UNITY_AUDIODSP_ERR_UNSUPPORTED;
    inst->p[index] = value;
    if (inst->kind >= 0 && inst->kind < 3) {
        pthread_mutex_lock(&g_mutex);
        g_stats[inst->kind].set_calls++;
        g_stats[inst->kind].last_param0 = inst->p[0];
        g_stats[inst->kind].last_param1 = inst->p[1];
        pthread_mutex_unlock(&g_mutex);
    }
    return UNITY_AUDIODSP_OK;
}

static UNITY_AUDIODSP_RESULT common_get_float(UnityAudioEffectState* state, int index, float* value, char* valuestr) {
    EffectInstance* inst = (EffectInstance*)state->effectdata;
    int maxp = (inst && inst->kind == 3) ? 1 : 2;
    if (!inst || index < 0 || index >= maxp) return UNITY_AUDIODSP_ERR_UNSUPPORTED;
    if (value) *value = inst->p[index];
    if (valuestr) valuestr[0] = 0;
    if (inst->kind >= 0 && inst->kind < 3) {
        pthread_mutex_lock(&g_mutex);
        g_stats[inst->kind].get_calls++;
        pthread_mutex_unlock(&g_mutex);
    }
    return UNITY_AUDIODSP_OK;
}

static UNITY_AUDIODSP_RESULT common_get_buf(UnityAudioEffectState* state, const char* name, float* buf, int n) {
    (void)state; (void)name; (void)buf; (void)n;
    return UNITY_AUDIODSP_OK;
}

static UNITY_AUDIODSP_RESULT spat_process(UnityAudioEffectState* state, float* inbuf, float* outbuf, unsigned int length, int inch, int outch) {
    EffectInstance* inst = (EffectInstance*)state->effectdata;
    float p0 = inst ? inst->p[0] : 0.5f;
    float p1 = inst ? inst->p[1] : 0.125f;
    float chmax[4] = {0, 0, 0, 0};
    for (unsigned int i = 0; i < length; i++) {
        for (int c = 0; c < inch && c < 4; c++) {
            float a = fabsf(inbuf[i * (unsigned int)inch + (unsigned int)c]);
            if (a > chmax[c]) chmax[c] = a;
        }
        float l = inch > 0 ? inbuf[i * (unsigned int)inch] : 0.0f;
        float r = inch > 1 ? inbuf[i * (unsigned int)inch + 1] : l;
        if (outch > 0) outbuf[i * (unsigned int)outch] = l * p0;
        if (outch > 1) outbuf[i * (unsigned int)outch + 1] = r * (p0 + p1);
        for (int c = 2; c < outch; c++) outbuf[i * (unsigned int)outch + (unsigned int)c] = 0.0f;
    }
    pthread_mutex_lock(&g_mutex);
    ProbeStats* st = &g_stats[0];
    st->process_calls++;
    record_common(st, state);
    st->inchannels = inch;
    st->outchannels = outch;
    st->length = length;
    st->last_param0 = p0;
    st->last_param1 = p1;
    for (int c = 0; c < 4; c++) if (chmax[c] > st->in_ch_max[c]) st->in_ch_max[c] = chmax[c];
    if (state->spatializerdata) {
        memcpy(st->listenermatrix, state->spatializerdata->listenermatrix, sizeof(st->listenermatrix));
        memcpy(st->sourcematrix, state->spatializerdata->sourcematrix, sizeof(st->sourcematrix));
        st->spatialblend = state->spatializerdata->spatialblend;
        st->reverbzonemix = state->spatializerdata->reverbzonemix;
        st->spread = state->spatializerdata->spread;
        st->stereopan = state->spatializerdata->stereopan;
        st->minDistance = state->spatializerdata->minDistance;
        st->maxDistance = state->spatializerdata->maxDistance;
    }
    pthread_mutex_unlock(&g_mutex);
    return UNITY_AUDIODSP_OK;
}

static UNITY_AUDIODSP_RESULT attn_process(UnityAudioEffectState* state, float* inbuf, float* outbuf, unsigned int length, int inch, int outch) {
    EffectInstance* inst = (EffectInstance*)state->effectdata;
    float gain = inst ? inst->p[1] : 0.8f;
    float chmax[4] = {0, 0, 0, 0};
    for (unsigned int i = 0; i < length; i++) {
        for (int c = 0; c < inch && c < 4; c++) {
            float a = fabsf(inbuf[i * (unsigned int)inch + (unsigned int)c]);
            if (a > chmax[c]) chmax[c] = a;
        }
        float l = inch > 0 ? inbuf[i * (unsigned int)inch] : 0.0f;
        float r = inch > 1 ? inbuf[i * (unsigned int)inch + 1] : l;
        if (outch > 0) outbuf[i * (unsigned int)outch] = l * gain;
        if (outch > 1) outbuf[i * (unsigned int)outch + 1] = r * gain;
        for (int c = 2; c < outch; c++) outbuf[i * (unsigned int)outch + (unsigned int)c] = 0.0f;
    }
    pthread_mutex_lock(&g_mutex);
    ProbeStats* st = &g_stats[1];
    st->process_calls++;
    record_common(st, state);
    st->inchannels = inch;
    st->outchannels = outch;
    st->length = length;
    for (int c = 0; c < 4; c++) if (chmax[c] > st->in_ch_max[c]) st->in_ch_max[c] = chmax[c];
    if (state->spatializerdata) {
        memcpy(st->listenermatrix, state->spatializerdata->listenermatrix, sizeof(st->listenermatrix));
        memcpy(st->sourcematrix, state->spatializerdata->sourcematrix, sizeof(st->sourcematrix));
        st->spatialblend = state->spatializerdata->spatialblend;
        st->reverbzonemix = state->spatializerdata->reverbzonemix;
        st->spread = state->spatializerdata->spread;
        st->stereopan = state->spatializerdata->stereopan;
        st->minDistance = state->spatializerdata->minDistance;
        st->maxDistance = state->spatializerdata->maxDistance;
    }
    pthread_mutex_unlock(&g_mutex);
    return UNITY_AUDIODSP_OK;
}

static UNITY_AUDIODSP_RESULT ambi_process(UnityAudioEffectState* state, float* inbuf, float* outbuf, unsigned int length, int inch, int outch) {
    EffectInstance* inst = (EffectInstance*)state->effectdata;
    float p0 = inst ? inst->p[0] : 0.75f;
    float p1 = inst ? inst->p[1] : 0.25f;
    float chmax[4] = {0, 0, 0, 0};
    for (unsigned int i = 0; i < length; i++) {
        for (int c = 0; c < inch && c < 4; c++) {
            float a = fabsf(inbuf[i * (unsigned int)inch + (unsigned int)c]);
            if (a > chmax[c]) chmax[c] = a;
        }
        float w = inch > 0 ? inbuf[i * (unsigned int)inch + 0] : 0.0f;
        float y = inch > 1 ? inbuf[i * (unsigned int)inch + 1] : 0.0f;
        float x = inch > 3 ? inbuf[i * (unsigned int)inch + 3] : 0.0f;
        if (outch > 0) outbuf[i * (unsigned int)outch + 0] = (w + p1 * y) * p0;
        if (outch > 1) outbuf[i * (unsigned int)outch + 1] = (w - p1 * y + 0.1f * x) * p0;
        for (int c = 2; c < outch; c++) outbuf[i * (unsigned int)outch + (unsigned int)c] = 0.0f;
    }
    pthread_mutex_lock(&g_mutex);
    ProbeStats* st = &g_stats[2];
    st->process_calls++;
    record_common(st, state);
    st->inchannels = inch;
    st->outchannels = outch;
    st->length = length;
    st->last_param0 = p0;
    st->last_param1 = p1;
    for (int c = 0; c < 4; c++) if (chmax[c] > st->in_ch_max[c]) st->in_ch_max[c] = chmax[c];
    if (state->ambisonicdata) {
        memcpy(st->listenermatrix, state->ambisonicdata->listenermatrix, sizeof(st->listenermatrix));
        memcpy(st->sourcematrix, state->ambisonicdata->sourcematrix, sizeof(st->sourcematrix));
        st->spatialblend = state->ambisonicdata->spatialblend;
        st->reverbzonemix = state->ambisonicdata->reverbzonemix;
        st->spread = state->ambisonicdata->spread;
        st->stereopan = state->ambisonicdata->stereopan;
        st->ambisonic_out_channels = state->ambisonicdata->ambisonicOutChannels;
        st->volume = state->ambisonicdata->volume;
    }
    pthread_mutex_unlock(&g_mutex);
    return UNITY_AUDIODSP_OK;
}

static UNITY_AUDIODSP_RESULT plain_process(UnityAudioEffectState* state, float* inbuf, float* outbuf, unsigned int length, int inch, int outch) {
    (void)state;
    int ch = inch < outch ? inch : outch;
    memset(outbuf, 0, (size_t)length * (size_t)outch * sizeof(float));
    for (unsigned int i = 0; i < length; i++) {
        for (int c = 0; c < ch; c++) outbuf[i * (unsigned int)outch + (unsigned int)c] = inbuf[i * (unsigned int)inch + (unsigned int)c];
    }
    return UNITY_AUDIODSP_OK;
}

static UnityAudioParameterDefinition g_spat_params[2] = {
    { "Gain", "", "Spatializer gain", 0.0f, 4.0f, 0.5f, 1.0f, 1.0f },
    { "Bias", "", "Right channel bias", -1.0f, 1.0f, 0.125f, 1.0f, 1.0f }
};

static UnityAudioParameterDefinition g_attn_params[2] = {
    { "AttnScale", "", "Attenuation multiplier", 0.0f, 2.0f, 0.4f, 1.0f, 1.0f },
    { "OutGain", "", "Output gain", 0.0f, 2.0f, 0.8f, 1.0f, 1.0f }
};

static UnityAudioParameterDefinition g_ambi_params[2] = {
    { "Gain", "", "Ambisonic gain", 0.0f, 4.0f, 0.75f, 1.0f, 1.0f },
    { "YawWeight", "", "Y channel weight", -2.0f, 2.0f, 0.25f, 1.0f, 1.0f }
};

static UnityAudioParameterDefinition g_plain_params[1] = {
    { "Level", "", "Plain level", 0.0f, 1.0f, 1.0f, 1.0f, 1.0f }
};

static UnityAudioEffectDefinition g_defs[4];
static UnityAudioEffectDefinition* g_def_ptrs[4];

EXPORT_API int UnityGetAudioEffectDefinitions(UnityAudioEffectDefinition*** descptr) {
    memset(g_defs, 0, sizeof(g_defs));

    g_defs[0].structsize = sizeof(UnityAudioEffectDefinition);
    g_defs[0].paramstructsize = sizeof(UnityAudioParameterDefinition);
    g_defs[0].apiversion = UNITY_AUDIO_PLUGIN_API_VERSION;
    g_defs[0].pluginversion = 0x010000;
    g_defs[0].channels = 0;
    g_defs[0].numparameters = 2;
    g_defs[0].flags = Flag_IsSpatializer;
    strncpy(g_defs[0].name, "ProbeSpatializer", sizeof(g_defs[0].name) - 1);
    g_defs[0].create = spat_create;
    g_defs[0].release = common_release;
    g_defs[0].reset = common_reset;
    g_defs[0].process = spat_process;
    g_defs[0].paramdefs = g_spat_params;
    g_defs[0].setfloatparameter = common_set_float;
    g_defs[0].getfloatparameter = common_get_float;
    g_defs[0].getfloatbuffer = common_get_buf;

    g_defs[1].structsize = sizeof(UnityAudioEffectDefinition);
    g_defs[1].paramstructsize = sizeof(UnityAudioParameterDefinition);
    g_defs[1].apiversion = UNITY_AUDIO_PLUGIN_API_VERSION;
    g_defs[1].pluginversion = 0x010000;
    g_defs[1].channels = 0;
    g_defs[1].numparameters = 2;
    g_defs[1].flags = Flag_IsSpatializer | Flag_AppliesDistanceAttenuation;
    strncpy(g_defs[1].name, "ProbeSpatializerAttn", sizeof(g_defs[1].name) - 1);
    g_defs[1].create = attn_create;
    g_defs[1].release = common_release;
    g_defs[1].reset = common_reset;
    g_defs[1].process = attn_process;
    g_defs[1].paramdefs = g_attn_params;
    g_defs[1].setfloatparameter = common_set_float;
    g_defs[1].getfloatparameter = common_get_float;
    g_defs[1].getfloatbuffer = common_get_buf;

    g_defs[2].structsize = sizeof(UnityAudioEffectDefinition);
    g_defs[2].paramstructsize = sizeof(UnityAudioParameterDefinition);
    g_defs[2].apiversion = UNITY_AUDIO_PLUGIN_API_VERSION;
    g_defs[2].pluginversion = 0x010000;
    g_defs[2].channels = 0;
    g_defs[2].numparameters = 2;
    g_defs[2].flags = Flag_IsAmbisonicDecoder | Flag_UseOutputChannelCount;
    strncpy(g_defs[2].name, "ProbeAmbisonic", sizeof(g_defs[2].name) - 1);
    g_defs[2].create = ambi_create;
    g_defs[2].release = common_release;
    g_defs[2].reset = common_reset;
    g_defs[2].process = ambi_process;
    g_defs[2].paramdefs = g_ambi_params;
    g_defs[2].setfloatparameter = common_set_float;
    g_defs[2].getfloatparameter = common_get_float;
    g_defs[2].getfloatbuffer = common_get_buf;

    g_defs[3].structsize = sizeof(UnityAudioEffectDefinition);
    g_defs[3].paramstructsize = sizeof(UnityAudioParameterDefinition);
    g_defs[3].apiversion = UNITY_AUDIO_PLUGIN_API_VERSION;
    g_defs[3].pluginversion = 0x010000;
    g_defs[3].channels = 0;
    g_defs[3].numparameters = 1;
    g_defs[3].flags = 0;
    strncpy(g_defs[3].name, "ProbePlainEffect", sizeof(g_defs[3].name) - 1);
    g_defs[3].create = plain_create;
    g_defs[3].release = common_release;
    g_defs[3].reset = common_reset;
    g_defs[3].process = plain_process;
    g_defs[3].paramdefs = g_plain_params;
    g_defs[3].setfloatparameter = common_set_float;
    g_defs[3].getfloatparameter = common_get_float;
    g_defs[3].getfloatbuffer = common_get_buf;

    for (int i = 0; i < 4; i++) g_def_ptrs[i] = &g_defs[i];
    *descptr = g_def_ptrs;
    return 4;
}

EXPORT_API void probe_reset_stats(int kind) {
    if (kind < 0 || kind >= 3) return;
    pthread_mutex_lock(&g_mutex);
    memset(&g_stats[kind], 0, sizeof(ProbeStats));
    pthread_mutex_unlock(&g_mutex);
}

EXPORT_API void probe_get_stats(int kind, ProbeStats* out) {
    if (kind < 0 || kind >= 3 || !out) return;
    pthread_mutex_lock(&g_mutex);
    *out = g_stats[kind];
    pthread_mutex_unlock(&g_mutex);
}

#else /* EXTRA_SPATIALIZER_NAME */

static UNITY_AUDIODSP_RESULT np_noop(UnityAudioEffectState* s) { (void)s; return UNITY_AUDIODSP_OK; }
static UNITY_AUDIODSP_RESULT np_proc(UnityAudioEffectState* s, float* inbuf, float* outbuf, unsigned int len, int inch, int outch) {
    (void)s; (void)inbuf; (void)inch;
    memset(outbuf, 0, (size_t)len * (size_t)outch * sizeof(float));
    return UNITY_AUDIODSP_OK;
}
static UnityAudioEffectDefinition g_np_def;
static UnityAudioEffectDefinition* g_np_ptr;

EXPORT_API int UnityGetAudioEffectDefinitions(UnityAudioEffectDefinition*** descptr) {
    memset(&g_np_def, 0, sizeof(g_np_def));
    g_np_def.structsize = sizeof(UnityAudioEffectDefinition);
    g_np_def.paramstructsize = sizeof(UnityAudioParameterDefinition);
    g_np_def.apiversion = UNITY_AUDIO_PLUGIN_API_VERSION;
    g_np_def.pluginversion = 0x010000;
    g_np_def.flags = Flag_IsSpatializer;
    strncpy(g_np_def.name, EXTRA_SPATIALIZER_NAME, sizeof(g_np_def.name) - 1);
    g_np_def.create = np_noop;
    g_np_def.release = np_noop;
    g_np_def.process = np_proc;
    g_np_ptr = &g_np_def;
    *descptr = &g_np_ptr;
    return 1;
}

EXPORT_API int probe_extra_ping(void) { return 1; }

#endif
