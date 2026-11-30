<?php

use App\Enums\MeetingCaptureStatus;
use App\Enums\MeetingProvider;
use App\Models\ConversationSession;
use App\Models\MeetingCaptureSession;
use App\Services\Recall\RecallCredentialService;
use Illuminate\Http\Client\ConnectionException;
use Illuminate\Http\Client\Factory;
use Illuminate\Http\Client\Request;
use Illuminate\Support\Facades\Config;
use Illuminate\Support\Facades\Http;

beforeEach(function () {
    Config::set('services.recall.api_key', 'recall-api-key-for-tests');
    Config::set('services.recall.webhook_secret', 'whsec_for_tests');
    Config::set('services.recall.region', 'us-west-2');
    Config::set('services.recall.base_url', 'https://us-west-2.recall.test');
    Config::set('services.recall.webhook_url', 'https://recall-tunnel.example.test/api/recall/webhooks');
    Config::set('services.recall.tunnel_host', 'recall-tunnel.example.test');

    Http::fake([
        'https://us-west-2.recall.test/api/v1/bot/*' => Http::response([
            'id' => 'bot-secret-id',
            'status' => 'ready',
        ], 201),
    ]);
});

it('validates before creating a conversation or bot', function () {
    $this->postJson('/meeting-captures', [
        'provider' => 'recall',
        'meeting_url' => 'https://teams.microsoft.com.example.test/l/meetup-join/secret',
        'idempotency_key' => (string) str()->uuid(),
    ])->assertUnprocessable();

    expect(ConversationSession::query()->count())->toBe(0)
        ->and(MeetingCaptureSession::query()->count())->toBe(0);
    Http::assertNothingSent();

    Config::set('services.recall.api_key');

    $this->postJson('/meeting-captures', [
        'provider' => 'recall',
        'meeting_url' => 'https://teams.microsoft.com/l/meetup-join/valid',
        'idempotency_key' => (string) str()->uuid(),
    ])->assertStatus(503)
        ->assertJsonPath('error.code', 'recall_not_configured');

    expect(ConversationSession::query()->count())->toBe(0)
        ->and(MeetingCaptureSession::query()->count())->toBe(0);
    Http::assertNothingSent();
});

it('returns a secret-free Recall readiness status', function () {
    $response = $this->getJson('/api/recall/status')
        ->assertOk()
        ->assertExactJson([
            'configured' => true,
            'region' => 'us-west-2',
            'webhook_url' => 'https://recall-tunnel.example.test/api/recall/webhooks',
            'webhook_ready' => true,
        ]);

    expect($response->getContent())
        ->not->toContain('recall-api-key-for-tests')
        ->not->toContain('whsec_for_tests');

    Config::set('services.recall.tunnel_host', 'other.example.test');

    $this->getJson('/api/recall/status')
        ->assertOk()
        ->assertJsonPath('webhook_ready', false);
});

it('starts Recall and local captures with safe responses', function () {
    $recall = $this->postJson('/meeting-captures', [
        'provider' => 'recall',
        'meeting_url' => 'HTTPS://TEAMS.MICROSOFT.COM/l/meetup-join/secret?context=credential#invite',
        'idempotency_key' => (string) str()->uuid(),
        'template_used' => 'discovery',
        'customer_name' => 'Ada',
        'customer_company' => 'Analytical Engines',
    ])->assertCreated()
        ->assertJsonPath('capture.provider', 'recall')
        ->assertJsonPath('capture.status', 'creating')
        ->assertJsonStructure([
            'capture' => ['id', 'conversation_id', 'provider', 'status', 'failure_code', 'failure_message'],
            'links' => ['events', 'stop', 'claim_analysis', 'insights', 'mcp_events'],
        ]);

    expect($recall->getContent())
        ->not->toContain('secret?context=credential')
        ->not->toContain('bot-secret-id')
        ->not->toContain('meeting_url_hash');

    $local = $this->postJson('/meeting-captures', [
        'provider' => 'local',
        'idempotency_key' => (string) str()->uuid(),
    ])->assertCreated()
        ->assertJsonPath('capture.provider', 'local')
        ->assertJsonPath('capture.status', 'active');

    expect(ConversationSession::query()->findOrFail(
        $recall->json('capture.conversation_id'),
    )->template_used)->toBe('discovery')
        ->and($local->json('capture.conversation_id'))->toBeInt();

    Http::assertSent(fn (Request $request): bool => $request->method() === 'POST'
        && $request->data()['meeting_url']
            === 'https://teams.microsoft.com/l/meetup-join/secret?context=credential');
});

it('replays start idempotently', function () {
    $idempotencyKey = (string) str()->uuid();
    $payload = [
        'provider' => 'recall',
        'meeting_url' => 'https://teams.microsoft.com/l/meetup-join/replay',
        'idempotency_key' => $idempotencyKey,
    ];

    $first = $this->postJson('/meeting-captures', $payload)->assertCreated();
    $second = $this->postJson('/meeting-captures', $payload)->assertOk();

    expect($second->json('capture.id'))->toBe($first->json('capture.id'))
        ->and($second->json('capture.conversation_id'))->toBe($first->json('capture.conversation_id'))
        ->and(ConversationSession::query()->count())->toBe(1)
        ->and(MeetingCaptureSession::query()->count())->toBe(1);

    Http::assertSentCount(2);
});

it('reconciles a timed out Recall create when a restarted client retries with a new key', function () {
    $originalKey = (string) str()->uuid();
    $createAttempts = 0;
    $lookupKeys = [];
    Http::swap(new Factory);
    Http::fake(['https://us-west-2.recall.test/api/v1/bot/*' => function (Request $request) use ($originalKey, &$createAttempts, &$lookupKeys) {
        if ($request->method() === 'POST') {
            $createAttempts++;

            throw new ConnectionException('connection timed out');
        }

        parse_str((string) parse_url($request->url(), PHP_URL_QUERY), $query);
        $lookupKeys[] = $query['metadata__clueless_idempotency_key'] ?? null;

        if (count($lookupKeys) < 4) {
            return Http::response(['results' => []]);
        }

        return Http::response(['results' => [[
            'id' => 'bot-recovered-after-timeout',
            'status' => 'joining_call',
            'metadata' => ['clueless_idempotency_key' => $originalKey],
        ]]]);
    }]);

    $this->postJson('/meeting-captures', [
        'provider' => 'recall',
        'meeting_url' => 'https://teams.microsoft.com/l/meetup-join/delayed?context=meeting',
        'idempotency_key' => $originalKey,
    ])->assertStatus(502)
        ->assertJsonPath('error.code', 'recall_create_ambiguous');

    $originalCapture = MeetingCaptureSession::query()->sole();
    $retry = [
        'provider' => 'recall',
        'meeting_url' => 'HTTPS://TEAMS.MICROSOFT.COM:443/l/meetup-join/delayed?context=meeting#invite',
        'idempotency_key' => (string) str()->uuid(),
    ];

    $this->postJson('/meeting-captures', $retry)
        ->assertStatus(502)
        ->assertJsonPath('error.code', 'recall_create_ambiguous');

    expect($createAttempts)->toBe(1);

    $this->postJson('/meeting-captures', $retry)
        ->assertOk()
        ->assertJsonPath('capture.id', $originalCapture->id)
        ->assertJsonPath('capture.conversation_id', $originalCapture->conversation_session_id)
        ->assertJsonPath('capture.status', 'joining')
        ->assertJsonPath('capture.failure_code', null);

    expect($originalCapture->refresh()->provider_bot_id)->toBe('bot-recovered-after-timeout')
        ->and(MeetingCaptureSession::query()->count())->toBe(1)
        ->and(ConversationSession::query()->count())->toBe(1)
        ->and($createAttempts)->toBe(1)
        ->and($lookupKeys)->toBe(array_fill(0, 4, $originalKey));
});

it('starts a new capture for the same link after an earlier capture ended', function () {
    $meetingUrl = 'https://teams.microsoft.com/l/meetup-join/recurring-meeting';
    $endedCapture = MeetingCaptureSession::query()->create([
        'conversation_session_id' => ConversationSession::factory()->create()->id,
        'provider' => MeetingProvider::Recall,
        'provider_bot_id' => 'bot-ended',
        'platform' => 'teams',
        'status' => MeetingCaptureStatus::Ended,
        'meeting_url_hash' => hash('sha256', $meetingUrl),
        'idempotency_key' => (string) str()->uuid(),
        'ended_at' => now(),
    ]);

    $response = $this->postJson('/meeting-captures', [
        'provider' => 'recall',
        'meeting_url' => $meetingUrl,
        'idempotency_key' => (string) str()->uuid(),
    ])->assertCreated();

    expect($response->json('capture.id'))->not->toBe($endedCapture->id)
        ->and($response->json('capture.conversation_id'))->not->toBe($endedCapture->conversation_session_id)
        ->and(MeetingCaptureSession::query()->count())->toBe(2)
        ->and(ConversationSession::query()->count())->toBe(2);
    expect(Http::recorded(fn (Request $request): bool => $request->method() === 'POST'))->toHaveCount(1);
});

it('starts a later capture after Recall confirms the earlier stopping bot ended', function () {
    $meetingUrl = 'https://teams.microsoft.com/l/meetup-join/recurring-meeting';
    $endedAt = now()->subMinutes(5)->startOfSecond();
    $stoppingCapture = MeetingCaptureSession::query()->create([
        'conversation_session_id' => ConversationSession::factory()->ongoing()->create()->id,
        'provider' => MeetingProvider::Recall,
        'provider_bot_id' => 'bot-earlier',
        'platform' => 'teams',
        'status' => MeetingCaptureStatus::Stopping,
        'meeting_url_hash' => hash('sha256', $meetingUrl),
        'idempotency_key' => (string) str()->uuid(),
        'started_at' => now()->subMinutes(25),
    ]);

    Http::swap(new Factory);
    Http::fake([
        'https://us-west-2.recall.test/api/v1/bot/bot-earlier/' => Http::response([
            'id' => 'bot-earlier',
            'status_changes' => [
                ['code' => 'in_call_recording', 'created_at' => now()->subMinutes(25)->toISOString()],
                ['code' => 'call_ended', 'created_at' => $endedAt->toISOString()],
                ['code' => 'done', 'created_at' => now()->subMinutes(4)->toISOString()],
            ],
        ]),
        'https://us-west-2.recall.test/api/v1/bot/*' => Http::response(['id' => 'bot-later', 'status' => 'ready'], 201),
    ]);

    $response = $this->postJson('/meeting-captures', [
        'provider' => 'recall',
        'meeting_url' => $meetingUrl,
        'idempotency_key' => (string) str()->uuid(),
    ])->assertCreated();

    expect($response->json('capture.id'))->not->toBe($stoppingCapture->id)
        ->and($response->json('capture.conversation_id'))->not->toBe($stoppingCapture->conversation_session_id)
        ->and($stoppingCapture->refresh()->status)->toBe(MeetingCaptureStatus::Ended)
        ->and($stoppingCapture->ended_at?->equalTo($endedAt))->toBeTrue()
        ->and($stoppingCapture->conversation->ended_at?->equalTo($endedAt))->toBeTrue()
        ->and(MeetingCaptureSession::query()->count())->toBe(2)
        ->and(ConversationSession::query()->count())->toBe(2);
    Http::assertSent(fn (Request $request): bool => $request->method() === 'GET'
        && $request->url() === 'https://us-west-2.recall.test/api/v1/bot/bot-earlier/');
    expect(Http::recorded(fn (Request $request): bool => $request->method() === 'POST'))->toHaveCount(1);
});

it('retries leaving and blocks a fresh start while Recall still reports the earlier bot present', function (string $providerStatus) {
    $meetingUrl = 'https://teams.microsoft.com/l/meetup-join/recurring-meeting';
    $stoppingCapture = MeetingCaptureSession::query()->create([
        'conversation_session_id' => ConversationSession::factory()->ongoing()->create()->id,
        'provider' => MeetingProvider::Recall,
        'provider_bot_id' => 'bot-earlier',
        'platform' => 'teams',
        'status' => MeetingCaptureStatus::Stopping,
        'meeting_url_hash' => hash('sha256', $meetingUrl),
        'idempotency_key' => (string) str()->uuid(),
        'started_at' => now()->subMinutes(25),
    ]);

    Http::swap(new Factory);
    Http::fake([
        'https://us-west-2.recall.test/api/v1/bot/bot-earlier/' => Http::response([
            'id' => 'bot-earlier',
            'status_changes' => [
                ['code' => 'joining_call', 'created_at' => now()->subMinutes(26)->toISOString()],
                ['code' => $providerStatus, 'created_at' => now()->subMinutes(25)->toISOString()],
            ],
        ]),
        'https://us-west-2.recall.test/api/v1/bot/bot-earlier/leave_call/' => Http::response([], 204),
        'https://us-west-2.recall.test/api/v1/bot/*' => Http::response(['id' => 'unexpected-bot'], 201),
    ]);

    $this->postJson('/meeting-captures', [
        'provider' => 'recall',
        'meeting_url' => $meetingUrl,
        'idempotency_key' => (string) str()->uuid(),
    ])->assertStatus(502)
        ->assertJsonPath('error.code', 'recall_capture_stopping');

    expect($stoppingCapture->refresh()->status)->toBe(MeetingCaptureStatus::Stopping)
        ->and(MeetingCaptureSession::query()->count())->toBe(1)
        ->and(ConversationSession::query()->count())->toBe(1);
    Http::assertSent(fn (Request $request): bool => $request->method() === 'GET'
        && $request->url() === 'https://us-west-2.recall.test/api/v1/bot/bot-earlier/');
    Http::assertSent(fn (Request $request): bool => $request->method() === 'POST'
        && $request->url() === 'https://us-west-2.recall.test/api/v1/bot/bot-earlier/leave_call/');
    expect(Http::recorded(fn (Request $request): bool => $request->method() === 'POST'
        && $request->url() === 'https://us-west-2.recall.test/api/v1/bot/'))->toHaveCount(0);
})->with(['in_call_recording', 'recording_permission_denied']);

function stoppingRecallCapture(string $meetingUrl, array $overrides = []): MeetingCaptureSession
{
    return MeetingCaptureSession::query()->create([
        'conversation_session_id' => ConversationSession::factory()->ongoing()->create()->id,
        'provider' => MeetingProvider::Recall,
        'provider_bot_id' => 'bot-earlier',
        'platform' => 'teams',
        'status' => MeetingCaptureStatus::Stopping,
        'meeting_url_hash' => hash('sha256', $meetingUrl),
        'idempotency_key' => (string) str()->uuid(),
        'started_at' => now()->subMinutes(25),
        ...$overrides,
    ]);
}

it('recovers and reconciles the original stopped bot when its local bot ID was never saved', function () {
    $meetingUrl = 'https://teams.microsoft.com/l/meetup-join/recurring-meeting';
    $stoppingCapture = stoppingRecallCapture($meetingUrl, ['provider_bot_id' => null]);
    $metadataQuery = 'metadata__clueless_idempotency_key='.$stoppingCapture->idempotency_key;

    Http::swap(new Factory);
    Http::fake([
        'https://us-west-2.recall.test/api/v1/bot/?'.$metadataQuery => Http::response(['results' => [[
            'id' => 'bot-recovered',
            'metadata' => ['clueless_idempotency_key' => $stoppingCapture->idempotency_key],
            'status_changes' => [['code' => 'call_ended', 'created_at' => now()->subMinutes(5)->toISOString()]],
        ]]]),
        'https://us-west-2.recall.test/api/v1/bot/bot-recovered/' => Http::response([
            'id' => 'bot-recovered',
            'status_changes' => [['code' => 'call_ended', 'created_at' => now()->subMinutes(5)->toISOString()]],
        ]),
        'https://us-west-2.recall.test/api/v1/bot/*' => Http::response(['id' => 'bot-later', 'status' => 'ready'], 201),
    ]);

    $response = $this->postJson('/meeting-captures', [
        'provider' => 'recall',
        'meeting_url' => $meetingUrl,
        'idempotency_key' => (string) str()->uuid(),
    ])->assertCreated();

    expect($response->json('capture.id'))->not->toBe($stoppingCapture->id)
        ->and($stoppingCapture->refresh()->status)->toBe(MeetingCaptureStatus::Ended)
        ->and($stoppingCapture->provider_bot_id)->toBe('bot-recovered')
        ->and(MeetingCaptureSession::query()->count())->toBe(2)
        ->and(ConversationSession::query()->count())->toBe(2);
    Http::assertSent(fn (Request $request): bool => $request->method() === 'GET'
        && parse_url($request->url(), PHP_URL_QUERY) === $metadataQuery);
    expect(Http::recorded(fn (Request $request): bool => $request->method() === 'POST'
        && $request->url() === 'https://us-west-2.recall.test/api/v1/bot/'))->toHaveCount(1);
});

it('does not verify a bot found only in a metadata listing when exact retrieval returns not found', function () {
    $meetingUrl = 'https://teams.microsoft.com/l/meetup-join/recurring-meeting';
    $stoppingCapture = stoppingRecallCapture($meetingUrl, ['provider_bot_id' => null]);
    $metadataQuery = 'metadata__clueless_idempotency_key='.$stoppingCapture->idempotency_key;

    Http::swap(new Factory);
    Http::fake([
        'https://us-west-2.recall.test/api/v1/bot/?'.$metadataQuery => Http::response(['results' => [[
            'id' => 'bot-recovered',
            'metadata' => ['clueless_idempotency_key' => $stoppingCapture->idempotency_key],
        ]]]),
        'https://us-west-2.recall.test/api/v1/bot/bot-recovered/' => Http::response(['detail' => 'Not found'], 404),
        'https://us-west-2.recall.test/api/v1/bot/*' => Http::response(['id' => 'unexpected-bot', 'status' => 'ready'], 201),
    ]);

    foreach ([(string) str()->uuid(), (string) str()->uuid()] as $retryKey) {
        $this->postJson('/meeting-captures', [
            'provider' => 'recall',
            'meeting_url' => $meetingUrl,
            'idempotency_key' => $retryKey,
        ])->assertStatus(502)
            ->assertJsonPath('error.code', 'recall_capture_unverified');

        expect($stoppingCapture->refresh()->status)->toBe(MeetingCaptureStatus::Stopping)
            ->and($stoppingCapture->provider_bot_id)->toBe('bot-recovered')
            ->and($stoppingCapture->recall_credential_fingerprint)->toBeNull();
    }

    expect(MeetingCaptureSession::query()->count())->toBe(1)
        ->and(ConversationSession::query()->count())->toBe(1);
    expect(Http::recorded(fn (Request $request): bool => $request->method() === 'GET'
        && parse_url($request->url(), PHP_URL_QUERY) === $metadataQuery))->toHaveCount(1);
    expect(Http::recorded(fn (Request $request): bool => $request->method() === 'GET'
        && $request->url() === 'https://us-west-2.recall.test/api/v1/bot/bot-recovered/'))->toHaveCount(2);
    Http::assertNotSent(fn (Request $request): bool => $request->method() === 'POST'
        && $request->url() === 'https://us-west-2.recall.test/api/v1/bot/');
});

it('keeps protecting the link when a legacy stopping bot cannot be found by its original key', function () {
    $meetingUrl = 'https://teams.microsoft.com/l/meetup-join/recurring-meeting';
    $stoppingCapture = stoppingRecallCapture($meetingUrl, ['provider_bot_id' => null]);
    $metadataQuery = 'metadata__clueless_idempotency_key='.$stoppingCapture->idempotency_key;

    Http::swap(new Factory);
    Http::fake(['https://us-west-2.recall.test/api/v1/bot/*' => Http::response(['results' => []])]);

    $this->postJson('/meeting-captures', [
        'provider' => 'recall',
        'meeting_url' => $meetingUrl,
        'idempotency_key' => (string) str()->uuid(),
    ])->assertStatus(502)
        ->assertJsonPath('error.code', 'recall_create_ambiguous');

    expect($stoppingCapture->refresh()->status)->toBe(MeetingCaptureStatus::Stopping)
        ->and($stoppingCapture->provider_bot_id)->toBeNull()
        ->and(MeetingCaptureSession::query()->count())->toBe(1)
        ->and(ConversationSession::query()->count())->toBe(1);
    Http::assertSent(fn (Request $request): bool => $request->method() === 'GET'
        && parse_url($request->url(), PHP_URL_QUERY) === $metadataQuery);
    Http::assertSentCount(1);
});

it('keeps the existing capture when the status lookup cannot verify the old bot', function (int $httpStatus, ?string $fingerprint, string $errorCode) {
    $meetingUrl = 'https://teams.microsoft.com/l/meetup-join/recurring-meeting';
    $attributes = $fingerprint === null ? [] : ['recall_credential_fingerprint' => $fingerprint];
    $stoppingCapture = stoppingRecallCapture($meetingUrl, $attributes);

    Http::swap(new Factory);
    Http::fake(['https://us-west-2.recall.test/api/v1/bot/*' => Http::response(['detail' => 'private provider error'], $httpStatus)]);

    $this->postJson('/meeting-captures', [
        'provider' => 'recall',
        'meeting_url' => $meetingUrl,
        'idempotency_key' => (string) str()->uuid(),
    ])->assertStatus(502)
        ->assertJsonPath('error.code', $errorCode)
        ->assertDontSee('private provider error');

    expect($stoppingCapture->refresh()->status)->toBe(MeetingCaptureStatus::Stopping)
        ->and(MeetingCaptureSession::query()->count())->toBe(1)
        ->and(ConversationSession::query()->count())->toBe(1);
    Http::assertSent(fn (Request $request): bool => $request->method() === 'GET'
        && $request->url() === 'https://us-west-2.recall.test/api/v1/bot/bot-earlier/');
    Http::assertSentCount(1);
})->with([
    'invalid credentials' => [401, null, 'recall_authentication_failed'],
    'insufficient permission' => [403, null, 'recall_authentication_failed'],
    'legacy missing fingerprint' => [404, null, 'recall_capture_unverified'],
    'different credentials or region' => [404, str_repeat('a', 64), 'recall_capture_unverified'],
]);

it('releases the link when the original Recall credentials no longer find a known bot', function () {
    $meetingUrl = 'https://teams.microsoft.com/l/meetup-join/recurring-meeting';
    $stoppingCapture = stoppingRecallCapture($meetingUrl, [
        'recall_credential_fingerprint' => app(RecallCredentialService::class)->fingerprint(),
    ]);

    Http::swap(new Factory);
    Http::fake([
        'https://us-west-2.recall.test/api/v1/bot/bot-earlier/' => Http::response(['detail' => 'Not found'], 404),
        'https://us-west-2.recall.test/api/v1/bot/*' => Http::response(['id' => 'bot-later', 'status' => 'ready'], 201),
    ]);

    $response = $this->postJson('/meeting-captures', [
        'provider' => 'recall',
        'meeting_url' => $meetingUrl,
        'idempotency_key' => (string) str()->uuid(),
    ])->assertCreated();

    expect($response->json('capture.id'))->not->toBe($stoppingCapture->id)
        ->and($stoppingCapture->refresh()->status)->toBeIn([MeetingCaptureStatus::Ended, MeetingCaptureStatus::Failed])
        ->and(MeetingCaptureSession::query()->count())->toBe(2)
        ->and(ConversationSession::query()->count())->toBe(2);
    Http::assertSent(fn (Request $request): bool => $request->method() === 'GET'
        && $request->url() === 'https://us-west-2.recall.test/api/v1/bot/bot-earlier/');
    expect(Http::recorded(fn (Request $request): bool => $request->method() === 'POST'
        && $request->url() === 'https://us-west-2.recall.test/api/v1/bot/'))->toHaveCount(1);
});

it('ends a capture locally when no provider create was reserved', function () {
    $meetingUrl = 'https://teams.microsoft.com/l/meetup-join/recurring-meeting';
    $unsentCapture = stoppingRecallCapture($meetingUrl, [
        'status' => MeetingCaptureStatus::Creating,
        'provider_bot_id' => null,
        'recall_create_reserved' => false,
        'started_at' => null,
    ]);

    $this->postJson("/meeting-captures/{$unsentCapture->id}/stop")
        ->assertOk()
        ->assertJsonPath('capture.status', 'ended');
    Http::assertNothingSent();

    $response = $this->postJson('/meeting-captures', [
        'provider' => 'recall',
        'meeting_url' => $meetingUrl,
        'idempotency_key' => (string) str()->uuid(),
    ])->assertCreated();

    expect($response->json('capture.id'))->not->toBe($unsentCapture->id)
        ->and($unsentCapture->refresh()->status)->toBe(MeetingCaptureStatus::Ended);
    expect(Http::recorded(fn (Request $request): bool => $request->method() === 'POST'
        && $request->url() === 'https://us-west-2.recall.test/api/v1/bot/'))->toHaveCount(1);
});

it('stops idempotently', function () {
    $conversation = ConversationSession::factory()->ongoing()->create();
    $capture = MeetingCaptureSession::query()->create([
        'conversation_session_id' => $conversation->id,
        'provider' => MeetingProvider::Recall,
        'provider_bot_id' => 'bot-to-stop',
        'platform' => 'teams',
        'status' => MeetingCaptureStatus::Active,
        'idempotency_key' => (string) str()->uuid(),
    ]);

    $this->postJson("/meeting-captures/{$capture->id}/stop")
        ->assertOk()
        ->assertJsonPath('capture.status', 'stopping');
    $this->postJson("/meeting-captures/{$capture->id}/stop")
        ->assertOk()
        ->assertJsonPath('capture.status', 'stopping');

    expect(Http::recorded(fn (Request $request): bool => str_ends_with($request->url(), '/leave_call/')))
        ->toHaveCount(1);
});

it('sanitizes hostile persisted failures on replay and stop', function () {
    $conversation = ConversationSession::factory()->ongoing()->create();
    $meetingUrl = 'https://teams.microsoft.com/l/meetup-join/hostile-failure';
    $capture = MeetingCaptureSession::query()->create([
        'conversation_session_id' => $conversation->id,
        'provider' => MeetingProvider::Recall,
        'provider_bot_id' => 'bot-hostile',
        'platform' => 'teams',
        'status' => MeetingCaptureStatus::Failed,
        'meeting_url_hash' => hash('sha256', $meetingUrl),
        'idempotency_key' => (string) str()->uuid(),
        'failure_code' => 'provider/fatal;drop-secret',
        'failure_message' => 'Provider says meeting credential=top-secret and /Users/private/path.',
    ]);

    $replay = $this->postJson('/meeting-captures', [
        'provider' => 'recall',
        'meeting_url' => $meetingUrl,
        'idempotency_key' => $capture->idempotency_key,
    ])->assertOk()
        ->assertJsonPath('capture.failure_code', 'recall_bot_failed')
        ->assertJsonPath('capture.failure_message', 'Meeting capture failed.');

    $stop = $this->postJson("/meeting-captures/{$capture->id}/stop")
        ->assertOk()
        ->assertJsonPath('capture.failure_code', 'recall_bot_failed')
        ->assertJsonPath('capture.failure_message', 'Meeting capture failed.');

    foreach ([$replay->getContent(), $stop->getContent()] as $content) {
        expect($content)
            ->not->toContain('provider/fatal')
            ->not->toContain('top-secret')
            ->not->toContain('/Users/private/path');
    }
});

it('sanitizes renderer-facing Recall catch errors from real upstream failures', function () {
    Http::swap(new Factory);
    Http::fake([
        'https://us-west-2.recall.test/*' => Http::response([
            'detail' => 'Authorization: Bearer upstream-secret',
            'meeting_url' => 'https://teams.microsoft.com/l/meetup-join/private-token',
        ], 500),
    ]);

    $upstreamFailure = $this->postJson('/meeting-captures', [
        'provider' => 'recall',
        'meeting_url' => 'https://teams.microsoft.com/l/meetup-join/upstream-failure',
        'idempotency_key' => (string) str()->uuid(),
    ])->assertStatus(502)
        ->assertExactJson([
            'error' => [
                'code' => 'recall_bot_failed',
                'message' => 'Meeting capture failed.',
            ],
        ]);

    $conversation = ConversationSession::factory()->ongoing()->create();
    $idempotencyKey = (string) str()->uuid();
    MeetingCaptureSession::query()->create([
        'conversation_session_id' => $conversation->id,
        'provider' => MeetingProvider::Recall,
        'platform' => 'teams',
        'status' => MeetingCaptureStatus::Creating,
        'meeting_url_hash' => hash(
            'sha256',
            'https://teams.microsoft.com/l/meetup-join/original',
        ),
        'idempotency_key' => $idempotencyKey,
    ]);

    $conflict = $this->postJson('/meeting-captures', [
        'provider' => 'recall',
        'meeting_url' => 'https://teams.microsoft.com/l/meetup-join/different',
        'idempotency_key' => $idempotencyKey,
    ])->assertStatus(409)
        ->assertExactJson([
            'error' => [
                'code' => 'recall_bot_failed',
                'message' => 'Meeting capture failed.',
            ],
        ]);

    foreach ([$upstreamFailure->getContent(), $conflict->getContent()] as $content) {
        expect($content)
            ->not->toContain('recall_http_500')
            ->not->toContain('recall_idempotency_conflict')
            ->not->toContain('upstream-secret')
            ->not->toContain('private-token')
            ->not->toContain('another meeting');
    }
});
