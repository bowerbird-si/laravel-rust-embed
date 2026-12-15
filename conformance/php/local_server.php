<?php

declare(strict_types=1);

/**
 * Deterministic local loopback HTTP fixture server for CurlClient transport tests.
 * Prints JSON {"port": <int>} on stdout once listening, then serves routes until EOF on stdin.
 */

$server = @stream_socket_server('tcp://127.0.0.1:0', $errno, $errstr);
if (!is_resource($server)) {
    fwrite(STDERR, "Failed to bind local server: $errstr ($errno)\n");
    exit(1);
}

$name = stream_socket_get_name($server, false);
if (!is_string($name) || !str_contains($name, ':')) {
    fwrite(STDERR, "Failed to determine local port\n");
    exit(1);
}
$port = (int) substr($name, strrpos($name, ':') + 1);
stream_set_blocking($server, false);
stream_set_blocking(STDIN, false);

fwrite(STDOUT, json_encode(['port' => $port]) . "\n");
fflush(STDOUT);

while (true) {
    $read = [$server, STDIN];
    $write = null;
    $except = null;
    $ready = @stream_select($read, $write, $except, 1, 0);
    if ($ready === false || $ready === 0) {
        continue;
    }

    if (in_array(STDIN, $read, true)) {
        $chunk = fread(STDIN, 1024);
        if ($chunk === '' || $chunk === false || feof(STDIN)) {
            break;
        }
    }

    if (!in_array($server, $read, true)) {
        continue;
    }

    $conn = @stream_socket_accept($server, 1);
    if (!is_resource($conn)) {
        continue;
    }

    stream_set_timeout($conn, 2);
    $raw = '';
    while (!str_contains($raw, "\r\n\r\n") && strlen($raw) < 65536) {
        $part = fread($conn, 4096);
        if ($part === '' || $part === false) {
            break;
        }
        $raw .= $part;
    }

    $lines = explode("\r\n", $raw);
    $requestLine = $lines[0] ?? 'GET / HTTP/1.1';
    $parts = explode(' ', $requestLine);
    $method = strtoupper($parts[0] ?? 'GET');
    $target = $parts[1] ?? '/';
    $headers = [];
    for ($i = 1; $i < count($lines); $i++) {
        if ($lines[$i] === '') {
            break;
        }
        $colon = strpos($lines[$i], ':');
        if ($colon !== false) {
            $hName = strtolower(trim(substr($lines[$i], 0, $colon)));
            $hVal = trim(substr($lines[$i], $colon + 1));
            $headers[$hName] = $hVal;
        }
    }

    $resp = handleRoute($method, $target, $headers, $port);
    $status = $resp['status'];
    $reason = $resp['reason'];
    $body = $resp['body'];
    $respHeaders = $resp['headers'];
    $respHeaders['Content-Length'] = (string) strlen($body);
    $respHeaders['Connection'] = 'close';

    $out = "HTTP/1.1 {$status} {$reason}\r\n";
    foreach ($respHeaders as $k => $v) {
        $out .= "{$k}: {$v}\r\n";
    }
    $out .= "\r\n{$body}";

    @fwrite($conn, $out);
    @fclose($conn);
}

fclose($server);

/**
 * @param array<string, string> $headers
 * @return array{status: int, reason: string, headers: array<string, string>, body: string}
 */
function handleRoute(string $method, string $target, array $headers, int $port): array
{
    $path = parse_url($target, PHP_URL_PATH) ?: '/';
    $queryStr = parse_url($target, PHP_URL_QUERY) ?: '';
    parse_str($queryStr, $query);

    if ($path === '/article') {
        $html = '<!doctype html><html lang="en"><head>'
            . '<title>Local Article</title>'
            . '<meta property="og:title" content="Local OG Title">'
            . '<meta name="description" content="Served over local HTTP">'
            . '</head><body><p>Hello</p></body></html>';
        return [
            'status' => 200,
            'reason' => 'OK',
            'headers' => ['Content-Type' => 'text/html; charset=utf-8'],
            'body' => $html,
        ];
    }

    if ($path === '/redirect-hop-1') {
        return [
            'status' => 301,
            'reason' => 'Moved Permanently',
            'headers' => ['Location' => '/redirect-hop-2'],
            'body' => '',
        ];
    }

    if ($path === '/redirect-hop-2') {
        return [
            'status' => 302,
            'reason' => 'Found',
            'headers' => ['Location' => '/echo-headers'],
            'body' => '',
        ];
    }

    if ($path === '/redirect-cross-host') {
        return [
            'status' => 302,
            'reason' => 'Found',
            'headers' => ['Location' => "http://other.example.test:{$port}/echo-headers"],
            'body' => '',
        ];
    }

    if ($path === '/redirect-loop') {
        $n = isset($query['n']) ? (int) $query['n'] : 1;
        return [
            'status' => 302,
            'reason' => 'Found',
            'headers' => ['Location' => '/redirect-loop?n=' . ($n + 1)],
            'body' => '',
        ];
    }

    if ($path === '/redirect-to-private') {
        return [
            'status' => 302,
            'reason' => 'Found',
            'headers' => ['Location' => 'http://127.0.0.1:' . $port . '/article'],
            'body' => '',
        ];
    }

    if ($path === '/echo-headers') {
        $echo = [
            'method' => $method,
            'has_authorization' => isset($headers['authorization']),
            'has_cookie' => isset($headers['cookie']),
            'referer' => $headers['referer'] ?? null,
            'user_agent' => $headers['user-agent'] ?? null,
        ];
        return [
            'status' => 200,
            'reason' => 'OK',
            'headers' => ['Content-Type' => 'application/json'],
            'body' => json_encode($echo, JSON_UNESCAPED_SLASHES),
        ];
    }

    if ($path === '/binary.png') {
        return [
            'status' => 200,
            'reason' => 'OK',
            'headers' => ['Content-Type' => 'image/png'],
            'body' => str_repeat("\x89PNG\r\n\x1a\n", 1024),
        ];
    }

    if ($path === '/clip.mp4') {
        return [
            'status' => 200,
            'reason' => 'OK',
            'headers' => ['Content-Type' => 'video/mp4'],
            'body' => str_repeat("\x00\x00\x00\x18ftypmp42", 1024),
        ];
    }

    return [
        'status' => 404,
        'reason' => 'Not Found',
        'headers' => ['Content-Type' => 'text/plain'],
        'body' => 'Not Found',
    ];
}
