<?php

namespace App\Services;

use App\Enums\MeetingProvider;
use App\Enums\SalesRole;
use App\Models\ConversationTranscript;
use App\Models\MeetingAnalysisDelivery;
use App\Models\MeetingCaptureSession;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Support\Collection;
use Illuminate\Support\Str;

final class MeetingAnalysisContextService
{
    private const CONTEXT_LIMIT = 8;

    private const GROUPED_SNAPSHOT_VERSION = 2;

    private const GROUP_ITEM_LIMIT = 50;

    public function constrainEligible(Builder $query, string $table): Builder
    {
        return $query
            ->where("{$table}.status", 'final')
            ->where("{$table}.provider", MeetingProvider::Recall->value)
            ->whereNotNull("{$table}.provider_item_id")
            ->whereIn("{$table}.speaker", [
                SalesRole::Salesperson->value,
                SalesRole::Customer->value,
            ]);
    }

    public function orderChronologically(Builder $query, string $table): Builder
    {
        return $query
            ->orderByRaw("{$table}.started_offset_ms IS NULL")
            ->orderBy("{$table}.started_offset_ms")
            ->orderBy("{$table}.order_index")
            ->orderBy("{$table}.id");
    }

    /**
     * @return Collection<int, ConversationTranscript>
     */
    public function orderedTranscripts(
        MeetingCaptureSession $capture,
        ?int $throughCursor = null,
    ): Collection {
        $query = ConversationTranscript::query()
            ->with('participant')
            ->where('meeting_capture_session_id', $capture->id)
            ->where('session_id', $capture->conversation_session_id);

        $this->constrainEligible($query, 'conversation_transcripts');

        if ($throughCursor !== null) {
            $query->where('conversation_transcripts.order_index', '<=', $throughCursor);
        }

        return $this->orderChronologically($query, 'conversation_transcripts')->get();
    }

    /**
     * @param  Collection<int, ConversationTranscript>  $ordered
     * @return Collection<int, ConversationTranscript>
     */
    public function priorTranscripts(
        MeetingAnalysisDelivery $delivery,
        Collection $ordered,
    ): Collection {
        $transcriptId = $delivery->conversation_transcript_id;
        $position = $ordered->search(
            fn (ConversationTranscript $candidate): bool => $candidate->id === $transcriptId,
        );

        return $position === false
            ? collect()
            : $ordered->take($position)->take(-self::CONTEXT_LIMIT)->values();
    }

    /**
     * @param  Collection<int, ConversationTranscript>  $ordered
     * @return array{
     *     current_provider_item_id: string,
     *     prior_provider_item_ids: array<int, string>
     * }|null
     */
    public function snapshot(
        MeetingAnalysisDelivery $delivery,
        Collection $ordered,
    ): ?array {
        $delivery->loadMissing('transcript');
        $currentItemId = $delivery->transcript?->provider_item_id;

        if (! is_string($currentItemId) || trim($currentItemId) === '') {
            return null;
        }

        return [
            'current_provider_item_id' => $currentItemId,
            'prior_provider_item_ids' => $this->priorTranscripts($delivery, $ordered)
                ->pluck('provider_item_id')
                ->values()
                ->all(),
        ];
    }

    /**
     * @param  Collection<int, ConversationTranscript>  $currentGroup
     * @param  array<int, array<string, mixed>>  $priorTurns
     * @param  array<int, array<string, mixed>>  $canonicalInsights
     * @return array<string, mixed>
     */
    public function groupedSnapshot(
        MeetingCaptureSession $capture,
        MeetingAnalysisDelivery $delivery,
        Collection $currentGroup,
        array $priorTurns,
        array $canonicalInsights,
    ): array {
        $currentGroup->each->loadMissing('participant');
        $currentTurn = $this->turnSnapshot($currentGroup);
        $anchor = $currentGroup->last();

        if (
            $currentTurn === null
            || ! $anchor instanceof ConversationTranscript
            || $anchor->id !== $delivery->conversation_transcript_id
            || $anchor->meeting_capture_session_id !== $capture->id
        ) {
            throw new \LogicException('Cannot create a grouped snapshot from invalid Recall evidence.');
        }

        $validatedPriorTurns = collect($priorTurns)
            ->map(fn (mixed $turn): ?array => $this->validTurnSnapshot($turn))
            ->filter()
            ->take(-self::CONTEXT_LIMIT)
            ->values()
            ->all();

        return [
            'version' => self::GROUPED_SNAPSHOT_VERSION,
            'current_turn' => $currentTurn,
            'prior_turns' => $validatedPriorTurns,
            'canonical_insights' => collect($canonicalInsights)
                ->map(fn (mixed $insight): ?array => $this->validCanonicalInsight($insight))
                ->filter()
                ->take(-max(0, (int) config('openai.recall_analysis.canonical_insight_limit', 12)))
                ->values()
                ->all(),
        ];
    }

    /**
     * @return array<string, mixed>|null
     */
    public function currentTurnSnapshot(mixed $snapshot): ?array
    {
        if (! $this->isGroupedSnapshot($snapshot)) {
            return null;
        }

        return $this->validTurnSnapshot($snapshot['current_turn']);
    }

    /**
     * @return Collection<int, ConversationTranscript>|null
     */
    public function resolveSnapshotTranscripts(
        MeetingAnalysisDelivery $delivery,
        mixed $snapshot,
    ): ?Collection {
        if ($this->isGroupedSnapshot($snapshot)) {
            return $this->resolveGroupedSnapshotTranscripts($delivery, $snapshot);
        }

        return $this->resolveLegacySnapshotTranscripts($delivery, $snapshot);
    }

    /**
     * @return Collection<int, array<string, mixed>>|null
     */
    public function resolveSnapshotTurns(MeetingAnalysisDelivery $delivery): ?Collection
    {
        $transcripts = $this->resolveSnapshotTranscripts($delivery, $delivery->evidence_snapshot);

        if ($transcripts === null) {
            return null;
        }

        if ($this->isGroupedSnapshot($delivery->evidence_snapshot)) {
            return collect([
                ...$delivery->evidence_snapshot['prior_turns'],
                $delivery->evidence_snapshot['current_turn'],
            ]);
        }

        return $transcripts
            ->map(fn (ConversationTranscript $transcript): ?array => $this->turnSnapshot(collect([$transcript])))
            ->filter()
            ->values();
    }

    /**
     * @return array<int, array<string, mixed>>
     */
    public function snapshotCanonicalInsights(MeetingAnalysisDelivery $delivery): array
    {
        $snapshot = $delivery->evidence_snapshot;

        if (! $this->isGroupedSnapshot($snapshot) || ! is_array($snapshot['canonical_insights'])) {
            return [];
        }

        return collect($snapshot['canonical_insights'])
            ->filter(fn (mixed $insight): bool => is_array($insight))
            ->values()
            ->all();
    }

    /**
     * @return Collection<int, ConversationTranscript>|null
     */
    private function resolveLegacySnapshotTranscripts(
        MeetingAnalysisDelivery $delivery,
        mixed $snapshot,
    ): ?Collection {
        if (! is_array($snapshot)) {
            return null;
        }

        $expectedKeys = [
            'current_provider_item_id',
            'prior_provider_item_ids',
        ];
        $actualKeys = array_keys($snapshot);
        sort($expectedKeys);
        sort($actualKeys);

        if ($actualKeys !== $expectedKeys) {
            return null;
        }

        $currentItemId = $snapshot['current_provider_item_id'];
        $priorItemIds = $snapshot['prior_provider_item_ids'];

        if (
            ! is_string($currentItemId)
            || trim($currentItemId) === ''
            || ! is_array($priorItemIds)
            || ! array_is_list($priorItemIds)
            || count($priorItemIds) > self::CONTEXT_LIMIT
        ) {
            return null;
        }

        foreach ($priorItemIds as $priorItemId) {
            if (! is_string($priorItemId) || trim($priorItemId) === '') {
                return null;
            }
        }

        $itemIds = [...$priorItemIds, $currentItemId];

        if (count(array_unique($itemIds, SORT_STRING)) !== count($itemIds)) {
            return null;
        }

        $capture = MeetingCaptureSession::query()->find($delivery->meeting_capture_session_id);

        if (! $capture) {
            return null;
        }

        $transcripts = ConversationTranscript::query()
            ->with('participant')
            ->where('meeting_capture_session_id', $capture->id)
            ->where('session_id', $capture->conversation_session_id)
            ->where('provider', MeetingProvider::Recall->value)
            ->where('status', 'final')
            ->whereIn('speaker', [
                SalesRole::Salesperson->value,
                SalesRole::Customer->value,
            ])
            ->whereIn('provider_item_id', $itemIds)
            ->get();

        if ($transcripts->count() !== count($itemIds)) {
            return null;
        }

        $transcriptsByItemId = $transcripts->keyBy('provider_item_id');
        $ordered = collect($itemIds)
            ->map(fn (string $itemId) => $transcriptsByItemId->get($itemId));

        if ($ordered->contains(null)) {
            return null;
        }

        $currentTranscript = $ordered->last();

        if (
            ! $currentTranscript instanceof ConversationTranscript
            || $currentTranscript->id !== $delivery->conversation_transcript_id
            || $currentTranscript->provider_item_id !== $currentItemId
        ) {
            return null;
        }

        return $ordered->values();
    }

    /**
     * @param  array<string, mixed>  $snapshot
     * @return Collection<int, ConversationTranscript>|null
     */
    private function resolveGroupedSnapshotTranscripts(
        MeetingAnalysisDelivery $delivery,
        array $snapshot,
    ): ?Collection {
        $currentTurn = $this->validTurnSnapshot($snapshot['current_turn'] ?? null);
        $priorTurns = $snapshot['prior_turns'] ?? null;
        $canonicalInsights = $snapshot['canonical_insights'] ?? null;

        if (
            $currentTurn === null
            || ! is_array($priorTurns)
            || ! array_is_list($priorTurns)
            || count($priorTurns) > self::CONTEXT_LIMIT
            || ! is_array($canonicalInsights)
            || ! array_is_list($canonicalInsights)
            || count($canonicalInsights) > max(
                0,
                (int) config('openai.recall_analysis.canonical_insight_limit', 12),
            )
        ) {
            return null;
        }

        if (collect($canonicalInsights)->contains(
            fn (mixed $insight): bool => $this->validCanonicalInsight($insight) === null,
        )) {
            return null;
        }

        $turns = collect($priorTurns)
            ->map(fn (mixed $turn): ?array => $this->validTurnSnapshot($turn))
            ->push($currentTurn);

        if ($turns->contains(null)) {
            return null;
        }

        $itemIds = $turns
            ->flatMap(fn (array $turn): array => $turn['provider_item_ids'])
            ->values();

        if (
            $itemIds->isEmpty()
            || $itemIds->uniqueStrict()->count() !== $itemIds->count()
        ) {
            return null;
        }

        $capture = MeetingCaptureSession::query()->find($delivery->meeting_capture_session_id);

        if (! $capture) {
            return null;
        }

        $transcripts = ConversationTranscript::query()
            ->with('participant')
            ->where('meeting_capture_session_id', $capture->id)
            ->where('session_id', $capture->conversation_session_id)
            ->where('provider', MeetingProvider::Recall->value)
            ->where('status', 'final')
            ->whereIn('speaker', [
                SalesRole::Salesperson->value,
                SalesRole::Customer->value,
            ])
            ->whereIn('provider_item_id', $itemIds)
            ->get()
            ->keyBy('provider_item_id');

        if ($transcripts->count() !== $itemIds->count()) {
            return null;
        }

        $ordered = $itemIds
            ->map(fn (string $itemId) => $transcripts->get($itemId));

        if ($ordered->contains(null)) {
            return null;
        }

        foreach ($turns as $turn) {
            $turnRows = collect($turn['provider_item_ids'])
                ->map(fn (string $itemId) => $transcripts->get($itemId));

            if ($this->turnSnapshot($turnRows) !== $turn) {
                return null;
            }
        }

        $currentTranscript = $ordered->last();

        if (
            ! $currentTranscript instanceof ConversationTranscript
            || $currentTranscript->id !== $delivery->conversation_transcript_id
            || $currentTranscript->provider_item_id !== last($currentTurn['provider_item_ids'])
        ) {
            return null;
        }

        $chronologicalIds = $this->orderChronologically(
            ConversationTranscript::query()
                ->where('meeting_capture_session_id', $capture->id)
                ->whereIn('provider_item_id', $itemIds),
            'conversation_transcripts',
        )->pluck('provider_item_id');

        if ($chronologicalIds->all() !== $itemIds->all()) {
            return null;
        }

        return $ordered->values();
    }

    /**
     * @return Collection<int, string>|null
     */
    public function snapshotEvidenceItemIds(MeetingAnalysisDelivery $delivery): ?Collection
    {
        $transcripts = $this->resolveSnapshotTranscripts(
            $delivery,
            $delivery->evidence_snapshot,
        );

        return $transcripts?->pluck('provider_item_id')->values();
    }

    /**
     * @return Collection<int, ConversationTranscript>|null
     */
    public function snapshotPriorTranscripts(MeetingAnalysisDelivery $delivery): ?Collection
    {
        $transcripts = $this->resolveSnapshotTranscripts(
            $delivery,
            $delivery->evidence_snapshot,
        );

        if ($transcripts === null) {
            return null;
        }

        if (! $this->isGroupedSnapshot($delivery->evidence_snapshot)) {
            return $transcripts->slice(0, -1)->values();
        }

        $priorCount = collect($delivery->evidence_snapshot['prior_turns'])
            ->sum(fn (array $turn): int => count($turn['provider_item_ids']));

        return $transcripts->take($priorCount)->values();
    }

    private function isGroupedSnapshot(mixed $snapshot): bool
    {
        if (! is_array($snapshot)) {
            return false;
        }

        $expectedKeys = ['canonical_insights', 'current_turn', 'prior_turns', 'version'];
        $actualKeys = array_keys($snapshot);
        sort($expectedKeys);
        sort($actualKeys);

        return $actualKeys === $expectedKeys
            && ($snapshot['version'] ?? null) === self::GROUPED_SNAPSHOT_VERSION;
    }

    /**
     * @param  Collection<int, ConversationTranscript>  $transcripts
     * @return array<string, mixed>|null
     */
    private function turnSnapshot(Collection $transcripts): ?array
    {
        if ($transcripts->isEmpty() || $transcripts->count() > self::GROUP_ITEM_LIMIT) {
            return null;
        }

        $first = $transcripts->first();

        if (! $first instanceof ConversationTranscript) {
            return null;
        }

        $sameSpeaker = $transcripts->every(
            fn (mixed $transcript): bool => $transcript instanceof ConversationTranscript
                && $transcript->meeting_participant_id === $first->meeting_participant_id
                && $transcript->speaker === $first->speaker
                && is_string($transcript->provider_item_id)
                && trim($transcript->provider_item_id) !== '',
        );

        if (! $sameSpeaker) {
            return null;
        }

        $last = $transcripts->last();

        return [
            'provider_item_ids' => $transcripts->pluck('provider_item_id')->values()->all(),
            'participant_id' => $first->meeting_participant_id,
            'display_name' => $first->participant?->display_name ?: 'Participant',
            'sales_role' => $first->speaker,
            'text' => Str::squish($transcripts->pluck('text')->implode(' ')),
            'started_offset_ms' => $first->started_offset_ms,
            'ended_offset_ms' => $last instanceof ConversationTranscript
                ? $last->ended_offset_ms
                : null,
        ];
    }

    /**
     * @return array<string, mixed>|null
     */
    private function validTurnSnapshot(mixed $turn): ?array
    {
        if (! is_array($turn)) {
            return null;
        }

        $expectedKeys = [
            'display_name',
            'ended_offset_ms',
            'participant_id',
            'provider_item_ids',
            'sales_role',
            'started_offset_ms',
            'text',
        ];
        $actualKeys = array_keys($turn);
        sort($expectedKeys);
        sort($actualKeys);

        if (
            $actualKeys !== $expectedKeys
            || ! is_array($turn['provider_item_ids'])
            || ! array_is_list($turn['provider_item_ids'])
            || $turn['provider_item_ids'] === []
            || count($turn['provider_item_ids']) > self::GROUP_ITEM_LIMIT
            || ! is_int($turn['participant_id'])
            || ! is_string($turn['display_name'])
            || trim($turn['display_name']) === ''
            || ! in_array($turn['sales_role'], [SalesRole::Salesperson->value, SalesRole::Customer->value], true)
            || ! is_string($turn['text'])
            || trim($turn['text']) === ''
            || ! (is_int($turn['started_offset_ms']) || $turn['started_offset_ms'] === null)
            || ! (is_int($turn['ended_offset_ms']) || $turn['ended_offset_ms'] === null)
        ) {
            return null;
        }

        foreach ($turn['provider_item_ids'] as $itemId) {
            if (! is_string($itemId) || trim($itemId) === '') {
                return null;
            }
        }

        if (count(array_unique($turn['provider_item_ids'], SORT_STRING)) !== count($turn['provider_item_ids'])) {
            return null;
        }

        return $turn;
    }

    /**
     * @return array<string, mixed>|null
     */
    private function validCanonicalInsight(mixed $insight): ?array
    {
        if (! is_array($insight)) {
            return null;
        }

        $expectedKeys = ['card_type', 'data', 'evidence_item_ids', 'id'];
        $actualKeys = array_keys($insight);
        sort($expectedKeys);
        sort($actualKeys);

        if (
            $actualKeys !== $expectedKeys
            || ! is_int($insight['id'])
            || ! in_array($insight['card_type'], [
                'pain_point',
                'discussion_topic',
                'talk_track',
                'objection',
                'customer_intelligence',
            ], true)
            || ! is_array($insight['data'])
            || ! is_array($insight['evidence_item_ids'])
            || ! array_is_list($insight['evidence_item_ids'])
        ) {
            return null;
        }

        foreach ($insight['evidence_item_ids'] as $itemId) {
            if (! is_string($itemId) || trim($itemId) === '') {
                return null;
            }
        }

        return $insight;
    }
}
