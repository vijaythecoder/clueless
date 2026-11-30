<?php

namespace App\Exceptions;

use RuntimeException;
use Throwable;

final class McpApprovalOutcomeUnknownException extends RuntimeException
{
    public function __construct(?Throwable $previous = null)
    {
        parent::__construct(
            'The MCP tool outcome could not be confirmed. Do not retry this approval.',
            0,
            $previous,
        );
    }
}
