<?php

declare(strict_types=1);

use Nyholm\Psr7\Factory\Psr17Factory;
use Psr\Http\Client\ClientInterface;
use Psr\Http\Message\RequestInterface;
use Psr\Http\Message\ResponseInterface;

/**
 * Deterministic in-memory PSR-18 client for synthetic conformance cases.
 * Never makes any network connection.
 */
final class SyntheticClient implements ClientInterface
{
    private Psr17Factory $factory;

    /** @var array<string, array{status?: int, headers?: array<string, string|list<string>>, body?: string, final_url?: string}> */
    private array $responses;

    /** @var list<array{method: string, url: string, headers: array<string, string>}> */
    public array $recorded = [];

    /**
     * @param array<string, array{status?: int, headers?: array<string, string|list<string>>, body?: string, final_url?: string}> $responses
     */
    public function __construct(array $responses)
    {
        $this->factory = new Psr17Factory();
        $this->responses = $responses;
    }

    public function sendRequest(RequestInterface $request): ResponseInterface
    {
        $url = (string) $request->getUri();
        $recordedHeaders = [];
        foreach ($request->getHeaders() as $name => $values) {
            $recordedHeaders[strtolower($name)] = implode(', ', $values);
        }
        ksort($recordedHeaders);
        $this->recorded[] = [
            'method' => $request->getMethod(),
            'url' => $url,
            'headers' => $recordedHeaders,
        ];

        $spec = $this->responses[$url] ?? null;
        if ($spec === null) {
            return $this->factory->createResponse(404)
                ->withHeader('Content-Type', 'text/plain')
                ->withBody($this->factory->createStream('Not Found'));
        }

        $status = (int) ($spec['status'] ?? 200);
        $response = $this->factory->createResponse($status);
        foreach ($spec['headers'] ?? [] as $name => $value) {
            if (is_array($value)) {
                foreach ($value as $item) {
                    $response = $response->withAddedHeader((string) $name, (string) $item);
                }
            } else {
                $response = $response->withAddedHeader((string) $name, (string) $value);
            }
        }
        if (isset($spec['final_url']) && is_string($spec['final_url']) && $spec['final_url'] !== '') {
            $response = $response->withAddedHeader('Content-Location', $spec['final_url']);
        }
        $body = (string) ($spec['body'] ?? '');

        return $response->withBody($this->factory->createStream($body));
    }
}
