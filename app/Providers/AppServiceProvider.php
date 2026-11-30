<?php

namespace App\Providers;

use Illuminate\Foundation\Console\ServeCommand;
use Illuminate\Support\ServiceProvider;

class AppServiceProvider extends ServiceProvider
{
    /**
     * Register any application services.
     */
    public function register(): void
    {
        //
    }

    /**
     * Bootstrap any application services.
     */
    public function boot(): void
    {
        if (! filter_var(getenv('RECALL_INGRESS_ONLY', true), FILTER_VALIDATE_BOOLEAN)) {
            return;
        }

        if ($this->app->runningInConsole()) {
            // Artisan serve filters the environment it passes to its HTTP worker when .env exists.
            ServeCommand::$passthroughVariables = array_values(array_unique([
                ...ServeCommand::$passthroughVariables,
                'RECALL_INGRESS_ONLY',
                'APP_CONFIG_CACHE',
                'APP_DEBUG',
                'DB_CONNECTION',
            ]));

            return;
        }

        $this->app['config']->set('app.debug', false);
        if (getenv('DB_CONNECTION', true) === 'nativephp') {
            $this->app['config']->set('database.default', 'nativephp');
        }
    }
}
