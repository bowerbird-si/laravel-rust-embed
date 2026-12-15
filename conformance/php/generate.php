<?php

declare(strict_types=1);

date_default_timezone_set('UTC');

require __DIR__ . '/vendor/autoload.php';
require __DIR__ . '/SyntheticClient.php';

use Embed\Detectors\Detector;
use Embed\Embed;
use Embed\EmbedCode;
use Embed\Extractor;
use Embed\ExtractorFactory;
use Embed\Http\BlockedRequestException;
use Embed\Http\Crawler;
use Embed\Http\CurlClient;
use Embed\Http\IpClassifier;
use Embed\Http\NetworkException;
use Embed\Http\UrlPolicy;
use Nyholm\Psr7\Factory\Psr17Factory;
use Psr\Http\Message\UriInterface;
use function Embed\clean;
use function Embed\getDirectory;
use function Embed\html;
use function Embed\isEmpty;
use function Embed\isHttp;
use function Embed\matchPath;
use function Embed\resolveUri;

final class CustomGreetingDetector extends Detector
{
    public function detect(): ?string
    {
        $title = $this->extractor->title;
        return is_string($title) ? 'Custom: ' . $title : null;
    }
}

final class CustomAdapterExtractor extends Extractor
{
    public function createCustomDetectors(): array
    {
        return [
            'providerName' => new class ($this) extends \Embed\Detectors\ProviderName {
                public function detect(): string
                {
                    return 'CustomProvider';
                }
            },
        ];
    }
}

$casesDir = dirname(__DIR__) . '/cases';
$outDir = dirname(__DIR__) . '/fixtures';
@mkdir($outDir, 0o755, true);

$installed = json_decode((string) file_get_contents(__DIR__ . '/vendor/composer/installed.json'), true, 512, JSON_THROW_ON_ERROR);
$versions = [];
foreach ($installed['packages'] ?? $installed as $package) {
    $versions[$package['name']] = $package['version'];
}
ksort($versions);

// Start local HTTP server for CurlClient transport cases.
$serverProc = proc_open(
    [PHP_BINARY, __DIR__ . '/local_server.php'],
    [0 => ['pipe', 'r'], 1 => ['pipe', 'w'], 2 => ['pipe', 'w']],
    $pipes
);
if (!is_resource($serverProc)) {
    fwrite(STDERR, "Failed to start local_server.php\n");
    exit(1);
}
$readyLine = fgets($pipes[1]);
if ($readyLine === false) {
    fwrite(STDERR, "local_server.php failed: " . stream_get_contents($pipes[2]) . "\n");
    exit(1);
}
$serverInfo = json_decode(trim($readyLine), true, 512, JSON_THROW_ON_ERROR);
$localPort = (int) $serverInfo['port'];

$manifestFiles = [];
$totalCases = 0;

try {
    $caseFiles = glob($casesDir . '/*.json') ?: [];
    sort($caseFiles);

    foreach ($caseFiles as $file) {
        $group = basename($file, '.json');
        $raw = json_decode((string) file_get_contents($file), true, 512, JSON_THROW_ON_ERROR);
        $outCases = [];

        foreach ($raw['cases'] as $case) {
            $outCases[] = [
                'id' => $case['id'],
                'kind' => $case['kind'],
                'input' => $case['input'],
                'expected' => runCase($case, $localPort),
            ];
        }

        $fixture = [
            'schema' => 1,
            'group' => $group,
            'cases' => $outCases,
        ];
        file_put_contents(
            "{$outDir}/{$group}.json",
            json_encode($fixture, JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE) . "\n"
        );
        $manifestFiles[] = [
            'file' => "{$group}.json",
            'group' => $group,
            'count' => count($outCases),
        ];
        $totalCases += count($outCases);
    }

    $manifest = [
        'format_version' => 1,
        'generated_by' => [
            'generator' => 'conformance/php/generate.php',
            'php' => PHP_VERSION,
            'packages' => $versions,
        ],
        'files' => $manifestFiles,
        'total' => $totalCases,
    ];
    file_put_contents(
        "{$outDir}/manifest.json",
        json_encode($manifest, JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE) . "\n"
    );
} finally {
    @fclose($pipes[0]);
    @fclose($pipes[1]);
    @fclose($pipes[2]);
    proc_close($serverProc);
}

/**
 * @param array<string, mixed> $case
 * @return mixed
 */
function runCase(array $case, int $localPort)
{
    $kind = (string) $case['kind'];
    $input = (array) $case['input'];

    return match ($kind) {
        'clean' => clean((string) $input['value'], (bool) ($input['allow_html'] ?? false)),
        'html' => html((string) $input['tag'], (array) $input['attributes'], isset($input['content']) ? (string) $input['content'] : null),
        'is_http' => isHttp((string) $input['uri']),
        'resolve_uri' => runResolveUri($input),
        'match_path' => matchPath((string) $input['pattern'], (string) $input['subject']),
        'get_directory' => getDirectory((string) $input['path'], (int) $input['position']),
        'is_empty' => isEmpty(...(array) $input['values']),
        'embed_code' => runEmbedCode($input),
        'ip_is_public' => IpClassifier::isPublic((string) $input['ip']),
        'ip_canonical' => IpClassifier::canonical((string) $input['ip']),
        'ip_equals' => IpClassifier::equals((string) $input['left'], (string) $input['right']),
        'url_policy' => runUrlPolicy($input),
        'extract' => runExtract($input),
        'extract_multi' => runExtractMulti($input),
        'document_query' => runDocumentQuery($input),
        'custom_factory' => runCustomFactory($input),
        'http_transport' => runHttpTransport($input, $localPort),
        default => throw new InvalidArgumentException("Unknown case kind: {$kind}"),
    };
}

/** @param array<string, mixed> $input */
function runResolveUri(array $input): string
{
    $factory = new Psr17Factory();
    $base = $factory->createUri((string) $input['base']);
    $target = $factory->createUri((string) $input['target']);
    return (string) resolveUri($base, $target);
}

/** @param array<string, mixed> $input */
function runEmbedCode(array $input): array
{
    $code = new EmbedCode(
        (string) $input['html'],
        isset($input['width']) ? (int) $input['width'] : null,
        isset($input['height']) ? (int) $input['height'] : null
    );
    return $code->jsonSerialize();
}

/** @param array<string, mixed> $input */
function runUrlPolicy(array $input): array
{
    $policy = UrlPolicy::default();
    if (!empty($input['allow_private'])) {
        $policy = $policy->allowPrivateNetworks();
    }
    if (!empty($input['allowed_hosts'])) {
        $policy = $policy->withAllowedHosts(...array_map('strval', (array) $input['allowed_hosts']));
    }
    if (array_key_exists('allowed_ports', $input) && $input['allowed_ports'] !== null) {
        $policy = $policy->withAllowedPorts(array_map('intval', (array) $input['allowed_ports']));
    }
    if (array_key_exists('dns', $input) && is_array($input['dns'])) {
        $dns = $input['dns'];
        $policy = $policy->withResolver(static function (string $host) use ($dns): array {
            $ips = $dns[$host] ?? [];
            return array_map('strval', (array) $ips);
        });
    }

    $factory = new Psr17Factory();
    try {
        $request = $factory->createRequest('GET', (string) $input['url']);
    } catch (InvalidArgumentException $e) {
        return ['outcome' => 'invalid_uri'];
    }

    try {
        $ips = $policy->validate($request);
        return ['outcome' => 'allowed', 'ips' => $ips];
    } catch (BlockedRequestException $e) {
        return ['outcome' => 'blocked', 'reason' => $e->getReason()];
    } catch (NetworkException $e) {
        return ['outcome' => 'network_error', 'code' => $e->getCode()];
    }
}

/** @param array<string, mixed> $input */
function makeSyntheticEmbed(array $input): array
{
    $client = new SyntheticClient((array) ($input['responses'] ?? []));
    $crawler = new Crawler($client);

    $policy = UrlPolicy::default();
    if (!empty($input['allow_private'])) {
        $policy = $policy->allowPrivateNetworks();
    }
    if (array_key_exists('dns', $input) && is_array($input['dns'])) {
        $dns = $input['dns'];
        $policy = $policy->withResolver(static function (string $host) use ($dns): array {
            return array_map('strval', (array) ($dns[$host] ?? ['93.184.216.34']));
        });
    } else {
        // Default synthetic resolver: all hostnames resolve to public 93.184.216.34 (never real DNS).
        $policy = $policy->withResolver(static fn (string $host): array => ['93.184.216.34']);
    }
    $crawler->setUrlPolicy($policy);

    $factory = new ExtractorFactory((array) ($input['settings'] ?? []));
    $embed = new Embed($crawler, $factory);

    return [$embed, $client, $factory];
}

function serializeExtractor(Extractor $info, bool $dateOnly = false): array
{
    $code = $info->code;
    $published = $info->publishedTime;
    $publishedStr = null;
    if ($published instanceof DateTimeInterface) {
        $utc = (clone $published)->setTimezone(new DateTimeZone('UTC'));
        $publishedStr = $dateOnly ? $utc->format('Y-m-d') : $utc->format('Y-m-d\TH:i:s\Z');
    }

    $languages = [];
    foreach ($info->languages as $lang => $uri) {
        $languages[(string) $lang] = (string) $uri;
    }
    ksort($languages);

    $oembedEndpoint = $info->getOEmbed()->getEndpoint();

    return [
        'title' => $info->title,
        'description' => $info->description,
        'url' => (string) $info->url,
        'code' => $code instanceof EmbedCode ? $code->jsonSerialize() : null,
        'image' => $info->image instanceof UriInterface ? (string) $info->image : null,
        'author_name' => $info->authorName,
        'author_url' => $info->authorUrl instanceof UriInterface ? (string) $info->authorUrl : null,
        'provider_name' => $info->providerName,
        'provider_url' => (string) $info->providerUrl,
        'favicon' => (string) $info->favicon,
        'icon' => $info->icon instanceof UriInterface ? (string) $info->icon : null,
        'feeds' => array_map(static fn (UriInterface $u): string => (string) $u, $info->feeds),
        'keywords' => array_values($info->keywords),
        'language' => $info->language,
        'languages' => $languages,
        'license' => $info->license,
        'cms' => $info->cms,
        'published_time' => $publishedStr,
        'redirect' => $info->redirect instanceof UriInterface ? (string) $info->redirect : null,
        'oembed_endpoint' => $oembedEndpoint instanceof UriInterface ? (string) $oembedEndpoint : null,
    ];
}

/** @param array<string, mixed> $input */
function runExtract(array $input): array
{
    [$embed, $client] = makeSyntheticEmbed($input);
    $info = $embed->get((string) $input['url']);
    $out = serializeExtractor($info, !empty($input['date_only']));
    if (!empty($input['record_requests'])) {
        $out['requested_urls'] = array_map(static fn (array $r): string => $r['url'], $client->recorded);
    }
    return $out;
}

/** @param array<string, mixed> $input */
function runExtractMulti(array $input): array
{
    [$embed] = makeSyntheticEmbed($input);
    $urls = array_map('strval', (array) $input['urls']);
    $infos = $embed->getMulti(...$urls);
    return array_map(static fn (Extractor $e): array => serializeExtractor($e), $infos);
}

/** @param array<string, mixed> $input */
function runDocumentQuery(array $input): array
{
    [$embed] = makeSyntheticEmbed($input);
    $info = $embed->get((string) $input['url']);
    $doc = $info->getDocument();

    if (!empty($input['remove_css'])) {
        foreach ((array) $input['remove_css'] as $sel) {
            $doc->removeCss((string) $sel);
        }
    }

    $results = [];
    foreach ((array) ($input['css_queries'] ?? []) as $q) {
        $attr = isset($q['attr']) ? (string) $q['attr'] : null;
        $qr = $doc->selectCss((string) $q['selector']);
        $results[$q['name']] = [
            'str' => $qr->str($attr),
            'str_all' => $qr->strAll($attr),
            'int' => $qr->int($attr),
            'url' => $qr->url($attr) !== null ? (string) $qr->url($attr) : null,
        ];
    }
    return $results;
}

/** @param array<string, mixed> $input */
function runCustomFactory(array $input): array
{
    [$embed, , $factory] = makeSyntheticEmbed($input);

    if (!empty($input['add_adapter'])) {
        $factory->addAdapter((string) $input['add_adapter'], CustomAdapterExtractor::class);
    }
    if (!empty($input['remove_adapter'])) {
        $factory->removeAdapter((string) $input['remove_adapter']);
    }
    if (!empty($input['add_custom_detector'])) {
        $factory->addDetector((string) $input['add_custom_detector'], CustomGreetingDetector::class);
    }

    $info = $embed->get((string) $input['url']);
    $out = serializeExtractor($info);
    if (!empty($input['add_custom_detector'])) {
        $detName = (string) $input['add_custom_detector'];
        $out['custom_detector'] = $info->$detName;
    }
    return $out;
}

/** @param array<string, mixed> $input */
function runHttpTransport(array $input, int $localPort): array
{
    $url = str_replace('{PORT}', (string) $localPort, (string) $input['url']);

    $curlClient = new CurlClient();
    if (!empty($input['client_settings'])) {
        $curlClient->setSettings((array) $input['client_settings']);
    }

    $policy = UrlPolicy::default();
    if (!empty($input['allow_private'])) {
        $policy = $policy->allowPrivateNetworks();
    }
    if (!empty($input['resolve_to_loopback'])) {
        $hosts = (array) $input['resolve_to_loopback'];
        $policy = $policy->withResolver(static function (string $host) use ($hosts): array {
            if (in_array($host, $hosts, true)) {
                return ['127.0.0.1'];
            }
            return [];
        });
    }
    $curlClient->setUrlPolicy($policy);

    $crawler = new Crawler($curlClient);
    if (!empty($input['headers'])) {
        $crawler->addDefaultHeaders((array) $input['headers']);
    }

    $embed = new Embed($crawler);

    try {
        $info = $embed->get($url);
        $body = (string) $info->getResponse()->getBody();
        $jsonBody = json_decode($body, true);
        if (is_array($jsonBody) && isset($jsonBody['referer']) && is_string($jsonBody['referer'])) {
            $jsonBody['referer'] = str_replace(":{$localPort}", ':{PORT}', $jsonBody['referer']);
        }
        return [
            'outcome' => 'ok',
            'status' => $info->getResponse()->getStatusCode(),
            'final_url' => str_replace(":{$localPort}", ':{PORT}', (string) $info->getUri()),
            'title' => $info->title,
            'code' => $info->code instanceof EmbedCode ? [
                'html' => str_replace(":{$localPort}", ':{PORT}', $info->code->html),
                'width' => $info->code->width,
                'height' => $info->code->height,
                'ratio' => $info->code->ratio,
            ] : null,
            'image' => $info->image instanceof UriInterface
                ? str_replace(":{$localPort}", ':{PORT}', (string) $info->image)
                : null,
            'body_empty' => $body === '',
            'echo' => is_array($jsonBody) ? $jsonBody : null,
        ];
    } catch (BlockedRequestException $e) {
        return [
            'outcome' => 'blocked',
            'reason' => $e->getReason(),
        ];
    } catch (NetworkException $e) {
        return [
            'outcome' => 'network_error',
            'code' => $e->getCode(),
        ];
    }
}
