<?php

use App\Http\Middleware\LimitRecallWebhookBody;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\Config;
use Illuminate\Support\Facades\Route;
use Symfony\Component\Process\Process;

beforeEach(function () {
    Config::set('services.recall.ingress_only', false);
    Config::set('services.recall.tunnel_host', 'recall-tunnel.test');
    Config::set('services.recall.webhook_max_bytes', 1048576);

    Route::any('/api/recall/webhooks', fn () => response('webhook route'));
    Route::any('/recall-webhook-boundary-test', fn () => response('local route'));
});

it('allows only post recall webhook on the configured tunnel host', function () {
    $this->post('http://recall-tunnel.test:443/api/recall/webhooks')
        ->assertOk();

    $this->get('http://recall-tunnel.test/api/recall/webhooks')
        ->assertNotFound();

    $this->post('http://recall-tunnel.test/recall-webhook-boundary-test')
        ->assertNotFound();
});

it('allows only post recall webhook in ingress only mode even with a spoofed host', function () {
    Config::set('services.recall.ingress_only', true);

    $this->post('http://spoofed-host.test/api/recall/webhooks')
        ->assertOk();

    $this->get('http://spoofed-host.test/api/recall/webhooks')
        ->assertNotFound();

    $this->post('http://spoofed-host.test/recall-webhook-boundary-test')
        ->assertNotFound();
});

it('honors the process ingress only marker when cached config is false and host is spoofed', function () {
    $previousIngressOnly = getenv('RECALL_INGRESS_ONLY');

    try {
        Config::set('services.recall.ingress_only', false);
        putenv('RECALL_INGRESS_ONLY=true');

        $this->post('http://spoofed-host.test/api/recall/webhooks')
            ->assertOk();

        $this->get('http://spoofed-host.test/api/recall/webhooks')
            ->assertNotFound();

        $this->post('http://spoofed-host.test/recall-webhook-boundary-test')
            ->assertNotFound();
    } finally {
        $previousIngressOnly === false
            ? putenv('RECALL_INGRESS_ONLY')
            : putenv('RECALL_INGRESS_ONLY='.$previousIngressOnly);
    }
});

it('registers the inherited dedicated ingress settings for the Artisan serve child', function () {
    $process = new Process([PHP_BINARY, '-r', <<<'PHP'
        require 'vendor/autoload.php';

        $application = require 'bootstrap/app.php';
        $application->make(Illuminate\Contracts\Console\Kernel::class)->bootstrap();

        echo json_encode(Illuminate\Foundation\Console\ServeCommand::$passthroughVariables, JSON_THROW_ON_ERROR);
        PHP], base_path(), [
        'RECALL_INGRESS_ONLY' => 'true',
        'DB_CONNECTION' => 'nativephp',
        'APP_DEBUG' => 'false',
    ]);

    $process->mustRun();

    expect(json_decode($process->getOutput(), true, flags: JSON_THROW_ON_ERROR))
        ->toContain('RECALL_INGRESS_ONLY', 'DB_CONNECTION', 'APP_DEBUG');
});

it('ignores x forwarded host', function () {
    $this->withHeader('X-Forwarded-Host', 'recall-tunnel.test')
        ->get('http://clueless.test/recall-webhook-boundary-test')
        ->assertOk();
});

it('preserves local routes', function () {
    $this->get('http://localhost/recall-webhook-boundary-test')
        ->assertOk();
});

it('requires the running desktop session credential independently of the request host', function () {
    $previousRunning = getenv('NATIVEPHP_RUNNING', true);
    $previousSecret = getenv('NATIVEPHP_SECRET', true);

    try {
        Config::set('nativephp-internal.running', false);
        Config::set('nativephp-internal.secret', 'previous-desktop-secret');
        putenv('NATIVEPHP_RUNNING=true');
        putenv('NATIVEPHP_SECRET=current-desktop-secret');

        $this->get('http://localhost/recall-webhook-boundary-test')->assertNotFound();
        $this->get('http://another-host.test/recall-webhook-boundary-test')->assertNotFound();
        $this->post('http://recall-tunnel.test/api/recall/webhooks')->assertNotFound();

        $this->get('http://127.0.0.1/recall-webhook-boundary-test', [
            'X-NativePHP-Secret' => 'previous-desktop-secret',
        ])->assertNotFound();

        $this->get('http://127.0.0.1/recall-webhook-boundary-test', [
            'X-NativePHP-Secret' => 'current-desktop-secret',
        ])->assertOk();

        $this->withUnencryptedCookie('_php_native', 'current-desktop-secret')
            ->get('http://localhost/recall-webhook-boundary-test')
            ->assertOk();

        putenv('NATIVEPHP_SECRET');
        $this->get('http://127.0.0.1/recall-webhook-boundary-test', [
            'X-NativePHP-Secret' => 'previous-desktop-secret',
        ])->assertNotFound();
    } finally {
        $previousRunning === false
            ? putenv('NATIVEPHP_RUNNING')
            : putenv('NATIVEPHP_RUNNING='.$previousRunning);
        $previousSecret === false
            ? putenv('NATIVEPHP_SECRET')
            : putenv('NATIVEPHP_SECRET='.$previousSecret);
    }
});

it('rejects content length above one mebibyte', function () {
    $request = Request::create('/api/recall/webhooks', 'POST', [], [], [], [
        'CONTENT_LENGTH' => '1048577',
    ]);

    $response = app(LimitRecallWebhookBody::class)->handle($request, fn () => response('accepted'));

    expect($response->getStatusCode())->toBe(413);
});

it('rejects an oversized raw body without content length', function () {
    $request = Request::create('/api/recall/webhooks', 'POST', [], [], [], [], str_repeat('a', 1048577));

    $response = app(LimitRecallWebhookBody::class)->handle($request, fn () => response('accepted'));

    expect($response->getStatusCode())->toBe(413);
});
