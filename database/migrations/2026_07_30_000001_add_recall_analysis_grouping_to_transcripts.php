<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Database\Schema\Blueprint;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Schema;

return new class extends Migration
{
    public function up(): void
    {
        Schema::table('conversation_transcripts', function (Blueprint $table) {
            $table->string('analysis_state')->nullable()->after('ended_offset_ms');
            $table->uuid('analysis_group_id')->nullable()->after('analysis_state');
            $table->string('analysis_skip_reason')->nullable()->after('analysis_group_id');
            $table->index(
                ['analysis_state', 'order_index'],
                'conversation_transcripts_recall_analysis_index',
            );
        });

        DB::table('conversation_transcripts')
            ->whereExists(function ($query): void {
                $query->selectRaw('1')
                    ->from('meeting_analysis_deliveries')
                    ->whereColumn(
                        'meeting_analysis_deliveries.conversation_transcript_id',
                        'conversation_transcripts.id',
                    );
            })
            ->update(['analysis_state' => 'grouped']);

        DB::table('conversation_transcripts')
            ->whereNull('analysis_state')
            ->where('provider', 'recall')
            ->where('status', 'final')
            ->whereIn('speaker', ['salesperson', 'customer'])
            ->whereNotNull('provider_item_id')
            ->update(['analysis_state' => 'pending']);
    }

    public function down(): void
    {
        Schema::table('conversation_transcripts', function (Blueprint $table) {
            $table->dropIndex('conversation_transcripts_recall_analysis_index');
            $table->dropColumn([
                'analysis_state',
                'analysis_group_id',
                'analysis_skip_reason',
            ]);
        });
    }
};
