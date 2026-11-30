<?php

namespace App\Http\Middleware;

use Closure;
use Illuminate\Http\Request;
use Symfony\Component\HttpFoundation\Response;

final class RestrictRecallTunnelHost
{
    public function handle(Request $request, Closure $next): Response
    {
        $ingressOnly = $this->isIngressOnly();
        $tunnelHost = $this->normalizeHost(config('services.recall.tunnel_host'));
        $host = $this->normalizeHost($request->headers->get('Host'));

        if (! $ingressOnly && ! $this->isAllowedApplicationRequest($request)) {
            return response('', 404);
        }

        if (! $ingressOnly && ($tunnelHost === '' || $host !== $tunnelHost)) {
            return $next($request);
        }

        if ($request->isMethod('POST') && $request->getPathInfo() === '/api/recall/webhooks') {
            return $next($request);
        }

        return response('', 404);
    }

    private function isIngressOnly(): bool
    {
        // Trust the worker's inherited environment instead of request-level SAPI variables.
        return filter_var(getenv('RECALL_INGRESS_ONLY', true), FILTER_VALIDATE_BOOLEAN)
            || (bool) config('services.recall.ingress_only', false);
    }

    private function isAllowedApplicationRequest(Request $request): bool
    {
        $runningInNativeProcess = filter_var(getenv('NATIVEPHP_RUNNING', true), FILTER_VALIDATE_BOOLEAN);

        if (! $runningInNativeProcess && ! config('nativephp-internal.running', false)) {
            return true;
        }

        $secret = $runningInNativeProcess
            ? getenv('NATIVEPHP_SECRET', true)
            : config('nativephp-internal.secret');

        if (! is_string($secret) || $secret === '') {
            return false;
        }

        $header = $request->headers->get('X-NativePHP-Secret');
        $cookie = $request->cookie('_php_native');

        return (is_string($header) && hash_equals($secret, $header))
            || (is_string($cookie) && hash_equals($secret, $cookie));
    }

    private function normalizeHost(mixed $host): string
    {
        if (! is_string($host)) {
            return '';
        }

        return strtolower(preg_replace('/:\\d+$/', '', trim($host)) ?? '');
    }
}
