<script setup lang="ts">
import type { Conversation, Turn } from '../../types';

defineProps<{ call: Conversation; turns: Turn[]; reviewing: boolean; reviewError: string }>();
const emit = defineEmits<{ regenerate: [] }>();
</script>

<template>
    <div class="pending">
        <p v-if="call.status === 'recording'" class="big">This call is still live. The review appears when it ends.</p>
        <p v-else-if="!turns.length" class="big">Nothing was said in this call, so there’s nothing to review.</p>
        <p v-else-if="reviewing" class="big"><span class="pulse" aria-hidden="true"></span>Reviewing the call…</p>
        <template v-else>
            <p class="big">No review for this call yet.</p>
            <button type="button" class="text flush-left again" @click="emit('regenerate')">Review this call</button>
        </template>
        <p v-if="reviewError && !reviewing" class="err">{{ reviewError }}</p>
    </div>
</template>

<style scoped>
.pending {
    margin-top: 40px;
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 12px;
}
.big {
    display: flex;
    align-items: center;
    gap: 12px;
    font-size: 18px;
    line-height: 1.65;
    color: var(--t2);
}
.pulse {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--accent);
    animation: breathe 2.4s ease-in-out infinite;
}
@media (prefers-reduced-motion: reduce) {
    .pulse {
        animation: none;
    }
}
</style>
