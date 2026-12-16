# Svelte and Inertia

`railwork new my-app --db postgres --frontend svelte` adds a Vite + Svelte starter. Run `npm install && npm run build` inside frontend before packing the app. Vite writes its static build to public/ui. Configure static hosting for this directory (or Rails' static file serving if verified for your target).

The starter is a separate frontend, not a preconfigured Inertia application. If you add an Inertia adapter, keep requests on the same origin, use the Rails server as the authorization source, and validate redirects and the asset-version handshake against workerd before deploying.
