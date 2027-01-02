FROM --platform=$BUILDPLATFORM node:24-bookworm-slim@sha256:57701ab7c5e907b8a28c043c4ae5dad66156fc2016bc05602f07d688cf2c0202 AS builder

WORKDIR /app

COPY package.json pnpm-lock.yaml pnpm-workspace.yaml ./
# INVARIANT: the frozen install applies each patch that package.json names, so the patch files come before it.
COPY patches ./patches
# INVARIANT: the frozen install reads the manifest of every workspace member.
COPY vendor/gears-frontx-templates/template-dashboard/src-app/mfe_packages/dashboard/package.json vendor/gears-frontx-templates/template-dashboard/src-app/mfe_packages/dashboard/

# WORKAROUND: node images past 24 ship no corepack, and its package collides with the image's yarn bins.
RUN npm install -g "pnpm@$(node -p 'require("/app/package.json").packageManager.split("@")[1]')"

RUN pnpm install --frozen-lockfile --ignore-scripts

COPY . .

ARG VITE_APP_RELEASE

RUN pnpm run build

FROM nginxinc/nginx-unprivileged:1.31-alpine@sha256:b5047b9b76845eac124358373c6852377c52e4b05834a47647e955dd91cb8f1e

# WORKAROUND: the base image runs unprivileged, and the steps below write under /etc/nginx.
USER root

# WORKAROUND: the pinned base digest keeps this layer cached until the parent
# changes. Bump the epoch so the upgrade runs again when Alpine ships a fix.
ARG SECURITY_EPOCH=2026-12-10
RUN echo "security epoch ${SECURITY_EPOCH}" \
    && apk upgrade --no-cache

COPY --from=builder /app/dist /usr/share/nginx/html
COPY docker-entrypoint.sh /docker-entrypoint.sh
RUN chmod +x /docker-entrypoint.sh

RUN mkdir -p /etc/nginx/snippets
COPY nginx/security-headers.conf /etc/nginx/snippets/security-headers.conf
COPY nginx/default.conf.template /etc/nginx/templates/default.conf.template

# INVARIANT: this id matches the chart. The id stays above 10000.
# INVARIANT: nginx writes its pid, its cache and its temp files as this user.
RUN addgroup -g 10003 -S frontend \
    && adduser -S -D -H -u 10003 -G frontend -g frontend frontend \
    && mkdir -p /tmp/client_temp /tmp/proxy_temp /tmp/fastcgi_temp /tmp/uwsgi_temp /tmp/scgi_temp \
    && chown -R 10003:10003 \
        /usr/share/nginx/html \
        /var/cache/nginx \
        /var/log/nginx \
        /etc/nginx/conf.d \
        /tmp

USER 10003

EXPOSE 8080
HEALTHCHECK --interval=10s --timeout=5s --start-period=10s --retries=3 \
  CMD ["curl", "-fsS", "-o", "/dev/null", "http://127.0.0.1:8080/healthz"]

ENTRYPOINT ["/docker-entrypoint.sh"]
CMD ["nginx", "-g", "daemon off;"]
