<?php

namespace App\Http\Requests;

use Illuminate\Foundation\Http\FormRequest;

class DecideMcpApprovalRequest extends FormRequest
{
    public function authorize(): bool
    {
        return true;
    }

    public function rules(): array
    {
        return [
            'approve' => ['required', 'boolean'],
        ];
    }
}
