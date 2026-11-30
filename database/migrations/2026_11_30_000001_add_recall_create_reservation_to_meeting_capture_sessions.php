<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Database\Schema\Blueprint;
use Illuminate\Support\Facades\Schema;

return new class extends Migration
{
    public function up(): void
    {
        Schema::table('meeting_capture_sessions', function (Blueprint $table) {
            $table->char('recall_credential_fingerprint', 64)->nullable();
            $table->boolean('recall_create_reserved')->nullable();
        });
    }

    public function down(): void
    {
        Schema::table('meeting_capture_sessions', function (Blueprint $table) {
            $table->dropColumn(['recall_credential_fingerprint', 'recall_create_reserved']);
        });
    }
};
