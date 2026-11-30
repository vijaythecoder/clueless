<?php

namespace App\Services;

use App\Enums\AnalysisDeliveryStatus;
use App\Enums\MeetingCaptureStatus;
use App\Enums\MeetingProvider;
use App\Enums\SalesRole;
use App\Models\ConversationInsight;
use App\Models\ConversationTranscript;
use App\Models\MeetingAnalysisDelivery;
use App\Models\MeetingCaptureSession;
use Illuminate\Support\Collection;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Str;

final class RecallAnalysisTurnPlanner
{
    public function __construct(
        private readonly MeetingAnalysisContextService $analysisContext,
    ) {}

    public function plan(
        MeetingCaptureSession $capture,
        int $throughCursor,
        bool $force = false,
    ): int {
        return DB::transaction(function () use ($capture, $throughCursor, $force): int {
            MeetingCaptureSession::query()
                ->whereKey($capture->id)
                ->lockForUpdate()
                ->firstOrFail();

            $pending = ConversationTranscript::query()
                ->with('participant')
                ->where('meeting_capture_session_id', $capture->id)
                ->where('session_id', $capture->conversation_session_id)
                ->where('provider', MeetingProvider::Recall->value)
                ->where('status', 'final')
                ->where('analysis_state', 'pending')
                ->where('order_index', '<=', $throughCursor)
                ->whereIn('speaker', [
                    SalesRole::Salesperson->value,
                    SalesRole::Customer->value,
                ])
                ->orderByRaw('started_offset_ms IS NULL')
                ->orderBy('started_offset_ms')
                ->orderBy('order_index')
                ->orderBy('id')
                ->lockForUpdate()
                ->get();

            if ($pending->isEmpty()) {
                return 0;
            }

            $groups = $this->groups($pending);
            $planned = 0;

            foreach ($groups as $index => $group) {
                if (! $this->isReady($group, isset($groups[$index + 1]), $force || $capture->status === MeetingCaptureStatus::Ended)) {
                    continue;
                }

                $text = Str::squish($group->pluck('text')->implode(' '));

                if (! $this->isReasoningQuality($text)) {
                    ConversationTranscript::query()
                        ->whereIn('id', $group->pluck('id'))
                        ->update([
                            'analysis_state' => 'skipped',
                            'analysis_skip_reason' => 'low_signal',
                            'updated_at' => now(),
                        ]);

                    continue;
                }

                $groupId = (string) Str::uuid();
                $anchor = $group->last();

                if (! $anchor instanceof ConversationTranscript) {
                    continue;
                }

                $delivery = MeetingAnalysisDelivery::query()->firstOrCreate(
                    ['conversation_transcript_id' => $anchor->id],
                    [
                        'meeting_capture_session_id' => $capture->id,
                        'status' => AnalysisDeliveryStatus::Pending,
                    ],
                );

                ConversationTranscript::query()
                    ->whereIn('id', $group->pluck('id'))
                    ->update([
                        'analysis_state' => 'grouped',
                        'analysis_group_id' => $groupId,
                        'analysis_skip_reason' => null,
                        'updated_at' => now(),
                    ]);

                if ($delivery->evidence_snapshot === null) {
                    $delivery->update([
                        'evidence_snapshot' => $this->analysisContext->groupedSnapshot(
                            $capture,
                            $delivery,
                            $group,
                            $this->priorTurnSnapshots($capture, $delivery),
                            $this->canonicalInsights($capture),
                        ),
                    ]);
                }

                $planned++;
            }

            return $planned;
        }, 3);
    }

    /**
     * @param  Collection<int, ConversationTranscript>  $pending
     * @return array<int, Collection<int, ConversationTranscript>>
     */
    private function groups(Collection $pending): array
    {
        $groups = [];
        $current = collect();
        $maxCharacters = max(
            1,
            (int) config('openai.recall_analysis.max_group_characters', 700),
        );

        foreach ($pending as $transcript) {
            $previous = $current->last();
            $candidateText = Str::squish($current->pluck('text')->push($transcript->text)->implode(' '));

            if (
                $previous instanceof ConversationTranscript
                && (
                    ! $this->sameAnalysisTurn($previous, $transcript)
                    || $current->count() >= 50
                    || mb_strlen($candidateText) > $maxCharacters
                )
            ) {
                $groups[] = $current;
                $current = collect();
            }

            $current->push($transcript);
        }

        if ($current->isNotEmpty()) {
            $groups[] = $current;
        }

        return $groups;
    }

    private function sameAnalysisTurn(
        ConversationTranscript $left,
        ConversationTranscript $right,
    ): bool {
        $sameSpeaker = $left->meeting_participant_id !== null
            && $left->meeting_participant_id === $right->meeting_participant_id;

        if (! $sameSpeaker) {
            return false;
        }

        if ($left->ended_offset_ms === null || $right->started_offset_ms === null) {
            return true;
        }

        return ($right->started_offset_ms - $left->ended_offset_ms)
            <= max(0, (int) config('openai.recall_analysis.merge_gap_ms', 1800));
    }

    /**
     * @param  Collection<int, ConversationTranscript>  $group
     */
    private function isReady(Collection $group, bool $hasFollowingGroup, bool $force): bool
    {
        if ($force || $hasFollowingGroup) {
            return true;
        }

        if (mb_strlen(Str::squish($group->pluck('text')->implode(' ')))
            >= max(1, (int) config('openai.recall_analysis.max_group_characters', 700))) {
            return true;
        }

        $last = $group->last();

        return $last instanceof ConversationTranscript
            && $last->created_at !== null
            && $last->created_at->lte(
                now()->subSeconds(max(
                    1,
                    (int) config('openai.recall_analysis.debounce_seconds', 2),
                )),
            );
    }

    private function isReasoningQuality(string $text): bool
    {
        $normalized = Str::lower(trim($text, " \t\n\r\0\x0B.,!?-"));

        if ($normalized === '' || preg_match(
            '/^(?:ah+|eh+|er+|hmm+|mhm+|mm+|oh+|okay|ok|right|sure|yeah|yep|yes|no|thanks|thank you|hello|hi|bye)$/u',
            $normalized,
        ) === 1) {
            return false;
        }

        $words = preg_split('/\s+/u', $normalized, -1, PREG_SPLIT_NO_EMPTY) ?: [];

        return mb_strlen($normalized)
            >= max(1, (int) config('openai.recall_analysis.minimum_characters', 12))
            || count($words)
            >= max(1, (int) config('openai.recall_analysis.minimum_words', 3));
    }

    /**
     * @return array<int, array<string, mixed>>
     */
    private function priorTurnSnapshots(
        MeetingCaptureSession $capture,
        MeetingAnalysisDelivery $current,
    ): array {
        return MeetingAnalysisDelivery::query()
            ->select('meeting_analysis_deliveries.*')
            ->join(
                'conversation_transcripts',
                'conversation_transcripts.id',
                '=',
                'meeting_analysis_deliveries.conversation_transcript_id',
            )
            ->where('meeting_analysis_deliveries.meeting_capture_session_id', $capture->id)
            ->where('meeting_analysis_deliveries.id', '!=', $current->id)
            ->whereNotNull('meeting_analysis_deliveries.evidence_snapshot')
            ->where('conversation_transcripts.order_index', '<', $current->transcript()->value('order_index'))
            ->orderByDesc('conversation_transcripts.order_index')
            ->limit(max(0, (int) config('openai.recall_analysis.context_turns', 8)))
            ->get()
            ->reverse()
            ->map(fn (MeetingAnalysisDelivery $delivery): ?array => $this->analysisContext
                ->currentTurnSnapshot($delivery->evidence_snapshot))
            ->filter()
            ->values()
            ->all();
    }

    /**
     * @return array<int, array<string, mixed>>
     */
    private function canonicalInsights(MeetingCaptureSession $capture): array
    {
        $limit = max(0, (int) config('openai.recall_analysis.canonical_insight_limit', 12));

        if ($limit === 0) {
            return [];
        }

        return ConversationInsight::query()
            ->where('session_id', $capture->conversation_session_id)
            ->whereIn('card_type', [
                'pain_point',
                'discussion_topic',
                'talk_track',
                'objection',
                'customer_intelligence',
            ])
            ->latest('captured_at')
            ->latest('id')
            ->limit(max($limit * 4, $limit))
            ->get()
            ->filter(fn (ConversationInsight $insight): bool => ($insight->metadata['analysis_driver'] ?? null) === 'responses'
                && ! is_int($insight->metadata['superseded_by_insight_id'] ?? null)
            )
            ->take($limit)
            ->reverse()
            ->map(fn (ConversationInsight $insight): array => [
                'id' => $insight->id,
                'card_type' => $insight->card_type,
                'data' => $insight->data,
                'evidence_item_ids' => $insight->metadata['evidence_item_ids'] ?? [],
            ])
            ->values()
            ->all();
    }
}
