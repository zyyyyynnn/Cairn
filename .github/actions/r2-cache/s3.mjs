import crypto from "node:crypto";
import http from "node:http";
import https from "node:https";
import { once } from "node:events";

const EMPTY_SHA256 = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
const REGION = "auto";
const SERVICE = "s3";

function sha256Hex(data) {
  return crypto.createHash("sha256").update(data).digest("hex");
}

function hmac(key, data) {
  return crypto.createHmac("sha256", key).update(data).digest();
}

function encodeRfc3986(value) {
  return encodeURIComponent(value).replace(
    /[!'()*]/g,
    (ch) => `%${ch.charCodeAt(0).toString(16).toUpperCase()}`,
  );
}

function encodePath(key) {
  return key.split("/").map(encodeRfc3986).join("/");
}

function formatAmzDate(date) {
  const iso = date.toISOString().replace(/[:-]|\.\d{3}/g, "");
  return { amzDate: iso, dateStamp: iso.slice(0, 8) };
}

function isRetryableStatus(status) {
  return status === 408 || status === 429 || (status >= 500 && status <= 599);
}

async function sleep(ms) {
  await new Promise((resolve) => setTimeout(resolve, ms));
}

function escapeXml(value) {
  return value
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&apos;");
}

const XML_ENTITIES = {
  "&amp;": "&",
  "&lt;": "<",
  "&gt;": ">",
  "&quot;": '"',
  "&apos;": "'",
};

function unescapeXml(value) {
  return value.replace(/&(?:amp|lt|gt|quot|apos);/g, (entity) => XML_ENTITIES[entity]);
}

export class R2Client {
  constructor({ endpoint, bucket, accessKeyId, secretAccessKey }) {
    const normalized = endpoint.replace(/\/+$/, "");
    this.endpointUrl = new URL(normalized);
    this.bucket = bucket;
    this.accessKeyId = accessKeyId;
    this.secretAccessKey = secretAccessKey;
    const isHttps = this.endpointUrl.protocol === "https:";
    this.transport = isHttps ? https : http;
    this.agent = new this.transport.Agent({
      keepAlive: true,
      maxSockets: 24,
      keepAliveMsecs: 15_000,
    });
  }

  destroy() {
    this.agent.destroy();
  }

  signRequest({ method, key, query = {}, headers = {}, body = Buffer.alloc(0) }) {
    const now = new Date();
    const { amzDate, dateStamp } = formatAmzDate(now);
    const payloadHash = body.length === 0 ? EMPTY_SHA256 : sha256Hex(body);
    const basePath = this.endpointUrl.pathname.replace(/\/+$/, "");
    const canonicalUri = key
      ? `${basePath}/${encodeRfc3986(this.bucket)}/${encodePath(key)}`
      : `${basePath}/${encodeRfc3986(this.bucket)}`;

    const queryPairs = Object.entries(query)
      .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
      .map(([k, v]) => `${encodeRfc3986(k)}=${encodeRfc3986(String(v))}`);
    const canonicalQuery = queryPairs.join("&");

    const normalizedHeaders = new Map();
    normalizedHeaders.set("host", this.endpointUrl.host);
    normalizedHeaders.set("x-amz-content-sha256", payloadHash);
    normalizedHeaders.set("x-amz-date", amzDate);
    for (const [rawKey, rawVal] of Object.entries(headers)) {
      if (rawVal === undefined || rawVal === null) continue;
      normalizedHeaders.set(rawKey.toLowerCase(), String(rawVal).trim());
    }

    const sortedHeaderNames = [...normalizedHeaders.keys()].sort();
    const canonicalHeaders = sortedHeaderNames
      .map((name) => `${name}:${normalizedHeaders.get(name)}\n`)
      .join("");
    const signedHeaders = sortedHeaderNames.join(";");

    const canonicalRequest = [
      method,
      canonicalUri,
      canonicalQuery,
      canonicalHeaders,
      signedHeaders,
      payloadHash,
    ].join("\n");

    const credentialScope = `${dateStamp}/${REGION}/${SERVICE}/aws4_request`;
    const stringToSign = [
      "AWS4-HMAC-SHA256",
      amzDate,
      credentialScope,
      sha256Hex(canonicalRequest),
    ].join("\n");

    const kDate = hmac(`AWS4${this.secretAccessKey}`, dateStamp);
    const kRegion = hmac(kDate, REGION);
    const kService = hmac(kRegion, SERVICE);
    const kSigning = hmac(kService, "aws4_request");
    const signature = hmac(kSigning, stringToSign).toString("hex");

    const requestHeaders = Object.fromEntries(normalizedHeaders.entries());
    requestHeaders.authorization =
      `AWS4-HMAC-SHA256 Credential=${this.accessKeyId}/${credentialScope}, ` +
      `SignedHeaders=${signedHeaders}, Signature=${signature}`;
    if (body.length > 0) {
      requestHeaders["content-length"] = String(body.length);
    }

    const requestPath = canonicalQuery ? `${canonicalUri}?${canonicalQuery}` : canonicalUri;
    return { requestPath, requestHeaders };
  }

  async rawRequest({ method, key, query = {}, headers = {}, body = Buffer.alloc(0), timeoutMs = 90_000 }) {
    const maxAttempts = 4;
    let lastError;
    for (let attempt = 1; attempt <= maxAttempts; attempt++) {
      try {
        const res = await this.#singleRequest({ method, key, query, headers, body, timeoutMs });
        if (isRetryableStatus(res.status) && attempt < maxAttempts) {
          await sleep(300 * 2 ** (attempt - 1));
          continue;
        }
        return res;
      } catch (err) {
        lastError = err;
        if (attempt < maxAttempts) {
          await sleep(300 * 2 ** (attempt - 1));
          continue;
        }
        throw err;
      }
    }
    throw lastError;
  }

  #singleRequest({ method, key, query, headers, body, timeoutMs }) {
    const { requestPath, requestHeaders } = this.signRequest({
      method,
      key,
      query,
      headers,
      body,
    });
    return new Promise((resolve, reject) => {
      const req = this.transport.request(
        {
          hostname: this.endpointUrl.hostname,
          port: this.endpointUrl.port || (this.endpointUrl.protocol === "https:" ? 443 : 80),
          path: requestPath,
          method,
          headers: requestHeaders,
          agent: this.agent,
        },
        (res) => {
          const chunks = [];
          res.on("data", (chunk) => chunks.push(chunk));
          res.on("end", () => {
            resolve({
              status: res.statusCode || 0,
              headers: res.headers,
              body: Buffer.concat(chunks),
            });
          });
          res.on("error", reject);
        },
      );
      req.setTimeout(timeoutMs, () => {
        req.destroy(new Error(`R2 ${method} ${key} timed out after ${timeoutMs}ms`));
      });
      req.on("error", reject);
      if (body.length > 0) {
        req.end(body);
      } else {
        req.end();
      }
    });
  }

  async listObjects(prefix = "") {
    const items = [];
    let continuationToken = "";
    while (true) {
      const query = { "list-type": "2", "max-keys": "1000" };
      if (prefix) query.prefix = prefix;
      if (continuationToken) query["continuation-token"] = continuationToken;
      const res = await this.rawRequest({ method: "GET", key: "", query, timeoutMs: 30_000 });
      if (res.status !== 200) {
        throw new Error(`R2 ListObjectsV2 failed with HTTP ${res.status}`);
      }
      const xml = res.body.toString("utf8");
      const contentRe = /<Contents>([\s\S]*?)<\/Contents>/g;
      let m;
      while ((m = contentRe.exec(xml)) !== null) {
        const block = m[1];
        const keyMatch = block.match(/<Key>([\s\S]*?)<\/Key>/);
        const sizeMatch = block.match(/<Size>(\d+)<\/Size>/);
        const lmMatch = block.match(/<LastModified>([^<]+)<\/LastModified>/);
        if (keyMatch) {
          items.push({
            key: unescapeXml(keyMatch[1]),
            size: sizeMatch ? Number(sizeMatch[1]) : 0,
            lastModified: lmMatch ? lmMatch[1] : "",
          });
        }
      }
      const truncMatch = xml.match(/<IsTruncated>(true|false)<\/IsTruncated>/);
      const tokenMatch = xml.match(/<NextContinuationToken>([\s\S]*?)<\/NextContinuationToken>/);
      if (truncMatch?.[1] === "true" && tokenMatch?.[1]) {
        continuationToken = unescapeXml(tokenMatch[1]);
      } else {
        break;
      }
    }
    return items;
  }

  async deleteObject(key) {
    const res = await this.rawRequest({ method: "DELETE", key, timeoutMs: 20_000 });
    if (res.status !== 204 && res.status !== 200 && res.status !== 404) {
      throw new Error(`R2 DELETE ${key} failed with HTTP ${res.status}`);
    }
  }

  async deleteObjects(keys) {
    if (keys.length === 0) return { deleted: 0, deletedKeys: [], failures: [] };
    const body = Buffer.from(
      "<Delete><Quiet>false</Quiet>" +
        keys.map((key) => `<Object><Key>${escapeXml(key)}</Key></Object>`).join("") +
        "</Delete>",
      "utf8",
    );
    const contentMd5 = crypto.createHash("md5").update(body).digest("base64");
    const res = await this.rawRequest({
      method: "POST",
      key: "",
      query: { delete: "" },
      headers: { "content-type": "application/xml", "content-md5": contentMd5 },
      body,
      timeoutMs: 60_000,
    });
    if (res.status !== 200) {
      throw new Error(`R2 DeleteObjects failed with HTTP ${res.status}`);
    }
    const xml = res.body.toString("utf8");
    const failures = [...xml.matchAll(/<Error>([\s\S]*?)<\/Error>/g)].map((match) => {
      const code = match[1].match(/<Code>([^<]+)<\/Code>/)?.[1] || "unknown";
      const key = unescapeXml(match[1].match(/<Key>([^<]+)<\/Key>/)?.[1] || "");
      return { key, code };
    });
    const requested = new Set(keys);
    const failedKeys = new Set(
      failures.map((failure) => failure.key).filter((key) => requested.has(key)),
    );
    const deletedSet = new Set(
      [...xml.matchAll(/<Deleted>([\s\S]*?)<\/Deleted>/g)]
        .map((match) => unescapeXml(match[1].match(/<Key>([^<]+)<\/Key>/)?.[1] || ""))
        .filter((key) => requested.has(key) && !failedKeys.has(key)),
    );
    for (const key of requested) {
      if (!deletedSet.has(key) && !failedKeys.has(key)) {
        failures.push({ key, code: "MissingFromResponse" });
      }
    }
    return { deleted: deletedSet.size, deletedKeys: [...deletedSet], failures };
  }

  async copyObjectInPlace(key, meta = {}) {
    const headers = {
      "x-amz-copy-source": `/${encodeRfc3986(this.bucket)}/${encodePath(key)}`,
      "x-amz-metadata-directive": "REPLACE",
      "content-type": "application/zstd",
    };
    for (const [k, v] of Object.entries(meta)) {
      if (v !== undefined && v !== null) {
        headers[`x-amz-meta-${k.toLowerCase()}`] = String(v);
      }
    }
    const res = await this.rawRequest({ method: "PUT", key, headers, timeoutMs: 60_000 });
    if (res.status !== 200) {
      throw new Error(`R2 CopyObject ${key} failed with HTTP ${res.status}`);
    }
  }

  async headObject(key) {
    const res = await this.rawRequest({ method: "HEAD", key, timeoutMs: 20_000 });
    if (res.status === 404) {
      return { exists: false, size: 0, meta: {} };
    }
    if (res.status !== 200) {
      throw new Error(`R2 HEAD ${key} failed with HTTP ${res.status}`);
    }
    const meta = {};
    for (const [headerName, headerVal] of Object.entries(res.headers)) {
      if (headerName.startsWith("x-amz-meta-")) {
        meta[headerName.slice("x-amz-meta-".length)] = String(headerVal);
      }
    }
    return {
      exists: true,
      size: Number(res.headers["content-length"] || 0),
      etag: res.headers.etag || "",
      lastModified: res.headers["last-modified"] || "",
      meta,
    };
  }

  async downloadToStream(key, totalSize, writable, { chunkSize = 16 * 1024 * 1024, concurrency = 8 } = {}) {
    if (totalSize <= 0) {
      writable.end();
      return 0;
    }

    const ranges = [];
    for (let start = 0; start < totalSize; start += chunkSize) {
      const end = Math.min(totalSize - 1, start + chunkSize - 1);
      ranges.push({ index: ranges.length, start, end });
    }

    const effectiveConcurrency = Math.min(concurrency, ranges.length);
    let nextFetch = 0;
    let nextWrite = 0;
    const ready = new Map();
    let aborted = false;
    let firstError = null;
    let notifyWriter = null;
    let notifyFetchers = [];

    const wakeWriter = () => {
      if (notifyWriter) {
        const fn = notifyWriter;
        notifyWriter = null;
        fn();
      }
    };

    const wakeFetchers = () => {
      const waiters = notifyFetchers;
      notifyFetchers = [];
      for (const fn of waiters) fn();
    };

    const fail = (err) => {
      if (!firstError) firstError = err;
      aborted = true;
      wakeWriter();
      wakeFetchers();
    };

    writable.on("error", fail);

    const fetchWorker = async () => {
      while (!aborted) {
        while (!aborted && ready.size >= effectiveConcurrency * 2) {
          await new Promise((resolve) => notifyFetchers.push(resolve));
        }
        if (aborted) return;
        const idx = nextFetch++;
        if (idx >= ranges.length) return;
        const { start, end } = ranges[idx];
        const headers = ranges.length === 1 ? {} : { range: `bytes=${start}-${end}` };
        try {
          const res = await this.rawRequest({
            method: "GET",
            key,
            headers,
            timeoutMs: 90_000,
          });
          if (res.status !== 200 && res.status !== 206) {
            throw new Error(`R2 GET ${key} [${start}-${end}] failed with HTTP ${res.status}`);
          }
          const expectedLen = end - start + 1;
          if (res.body.length !== expectedLen) {
            throw new Error(
              `R2 GET ${key} [${start}-${end}] length mismatch: got ${res.body.length}, expected ${expectedLen}`,
            );
          }
          ready.set(idx, res.body);
          wakeWriter();
        } catch (err) {
          fail(err);
          return;
        }
      }
    };

    const writerLoop = async () => {
      while (nextWrite < ranges.length && !aborted) {
        const buf = ready.get(nextWrite);
        if (!buf) {
          await new Promise((resolve) => {
            notifyWriter = resolve;
          });
          continue;
        }
        ready.delete(nextWrite);
        nextWrite++;
        wakeFetchers();
        if (!writable.write(buf)) {
          await once(writable, "drain");
        }
      }
    };

    const workers = Array.from({ length: effectiveConcurrency }, () => fetchWorker());
    await Promise.all([writerLoop(), ...workers]);
    if (firstError) {
      writable.destroy(firstError);
      throw firstError;
    }
    writable.end();
    return totalSize;
  }

  async uploadFromStream(
    key,
    readable,
    { meta = {}, partSize = 32 * 1024 * 1024, concurrency = 4, beforeCommit = null } = {},
  ) {
    const metaHeaders = {};
    for (const [k, v] of Object.entries(meta)) {
      if (v !== undefined && v !== null) {
        metaHeaders[`x-amz-meta-${k.toLowerCase()}`] = String(v);
      }
    }

    let uploadId = null;
    let totalBytes = 0;
    const completedParts = [];
    const inFlight = new Set();
    let partError = null;
    let pendingChunks = [];
    let pendingBytes = 0;
    let partNumber = 0;

    const createMultipart = async () => {
      const res = await this.rawRequest({
        method: "POST",
        key,
        query: { uploads: "" },
        headers: { ...metaHeaders, "content-type": "application/zstd" },
      });
      if (res.status !== 200) {
        throw new Error(`R2 CreateMultipartUpload ${key} failed with HTTP ${res.status}`);
      }
      const match = res.body.toString("utf8").match(/<UploadId>([^<]+)<\/UploadId>/);
      if (!match) {
        throw new Error(`R2 CreateMultipartUpload ${key} returned no UploadId`);
      }
      uploadId = match[1];
    };

    const uploadPart = async (num, buffer) => {
      const res = await this.rawRequest({
        method: "PUT",
        key,
        query: { partNumber: num, uploadId },
        body: buffer,
        timeoutMs: 120_000,
      });
      if (res.status !== 200) {
        throw new Error(`R2 UploadPart ${key} #${num} failed with HTTP ${res.status}`);
      }
      const etag = res.headers.etag;
      if (!etag) {
        throw new Error(`R2 UploadPart ${key} #${num} returned no ETag`);
      }
      completedParts.push({ partNumber: num, etag });
    };

    const schedulePart = async (buffer) => {
      if (partError) throw partError;
      if (!uploadId) {
        await createMultipart();
      }
      const num = ++partNumber;
      const promise = uploadPart(num, buffer)
        .catch((err) => {
          if (!partError) partError = err;
        })
        .finally(() => inFlight.delete(promise));
      inFlight.add(promise);
      if (inFlight.size >= concurrency) {
        await Promise.race(inFlight);
        if (partError) throw partError;
      }
    };

    try {
      for await (const chunk of readable) {
        if (partError) throw partError;
        pendingChunks.push(chunk);
        pendingBytes += chunk.length;
        totalBytes += chunk.length;
        while (pendingBytes >= partSize) {
          const combined = Buffer.concat(pendingChunks, pendingBytes);
          const partBuf = combined.subarray(0, partSize);
          const remainder = combined.subarray(partSize);
          pendingChunks = remainder.length > 0 ? [remainder] : [];
          pendingBytes = remainder.length;
          await schedulePart(partBuf);
        }
      }

      if (!uploadId) {
        if (beforeCommit) await beforeCommit();
        if (totalBytes === 0) {
          throw new Error(`Refusing to upload empty archive for ${key}`);
        }
        const singleBody = pendingBytes > 0 ? Buffer.concat(pendingChunks, pendingBytes) : Buffer.alloc(0);
        const res = await this.rawRequest({
          method: "PUT",
          key,
          headers: { ...metaHeaders, "content-type": "application/zstd" },
          body: singleBody,
          timeoutMs: 120_000,
        });
        if (res.status !== 200) {
          throw new Error(`R2 PUT ${key} failed with HTTP ${res.status}`);
        }
        return { bytes: totalBytes, parts: 1 };
      }

      if (pendingBytes > 0) {
        const finalBuf = Buffer.concat(pendingChunks, pendingBytes);
        await schedulePart(finalBuf);
      }
      await Promise.all(inFlight);
      if (partError) throw partError;
      if (beforeCommit) await beforeCommit();

      completedParts.sort((a, b) => a.partNumber - b.partNumber);
      const xmlBody =
        "<CompleteMultipartUpload>" +
        completedParts
          .map(
            (p) =>
              `<Part><PartNumber>${p.partNumber}</PartNumber><ETag>${escapeXml(p.etag)}</ETag></Part>`,
          )
          .join("") +
        "</CompleteMultipartUpload>";
      const completeRes = await this.rawRequest({
        method: "POST",
        key,
        query: { uploadId },
        headers: { "content-type": "application/xml" },
        body: Buffer.from(xmlBody, "utf8"),
      });
      if (completeRes.status !== 200) {
        throw new Error(`R2 CompleteMultipartUpload ${key} failed with HTTP ${completeRes.status}`);
      }
      return { bytes: totalBytes, parts: completedParts.length };
    } catch (err) {
      if (uploadId) {
        try {
          await Promise.allSettled(inFlight);
          await this.rawRequest({ method: "DELETE", key, query: { uploadId }, timeoutMs: 20_000 });
        } catch {
          // Best-effort abort so orphan multipart uploads do not linger in R2.
        }
      }
      throw err;
    }
  }
}
