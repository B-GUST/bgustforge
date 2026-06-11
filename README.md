# BGUST Forge (`bgustforge`) 🚀

`bgustforge` es el microservicio de **API Gateway, Enrutador Multitenant y Orquestador de Contenedores** del ecosistema local de IA `bgustecosystem`. 

Construido en Rust utilizando [Axum](https://github.com/tokio-rs/axum) y [Bollard](https://github.com/fabiand/bollard), actúa como el punto de entrada central unificado para los microservicios locales y automatiza la ejecución de contenedores.

---

## 🏗️ Arquitectura del Proyecto

El siguiente diagrama ilustra cómo se posiciona `bgustforge` en la arquitectura general del ecosistema:

```mermaid
graph TD
    Client[Cliente / Frontend] -->|HTTP Puerto 8080| Forge[bgustforge API Gateway]
    
    subgraph bgustforge [Componente bgustforge]
        Forge --> Proxy[Proxy Handler]
        Forge --> Orch[Docker Orchestrator]
        Proxy --> Auth[Multi-tenant Auth Extractor]
        Orch --> WAL[(ecosystem_wal.log)]
    end
    
    subgraph Microservicios [Ecosistema Interno]
        Proxy -->|/v1/flows | Flow[bgustflow: Puerto 5005]
        Proxy -->|/v1/models | Server[bgustserver: Puerto 8000]
    end
    
    subgraph Infraestructura [Docker Daemon]
        Orch -->|Unix Socket| Docker[Docker API]
        Docker -->|Spawns| JobContainers[Contenedores de Tareas / Trabajos]
    end
```

---

## 🌟 Características Principales

### 1. Reverse Proxy & Enrutamiento Dinámico
El gateway recibe peticiones en el puerto `8080` y enruta dinámicamente según la ruta de la solicitud:
*   `**/v1/flows/**` y `**/v1/threads/**` se redirigen a **`bgustflow`** (puerto `5005`).
*   `**/v1/models/**` y `**/v1/predict/**` se redirigen a **`bgustserver`** (puerto `8000`).

### 2. Extracción y Propagación de Contexto Multi-Tenant
*   **Tenant ID:** Extrae el token del header `Authorization: Bearer <tenant_id>`. Si no está presente, asigna `default_tenant`.
*   **User ID:** Lee el encabezado `X-User-ID` (por defecto `default_user`).
*   Ambos valores se inyectan en las peticiones río abajo (downstream) como encabezados normalizados:
    *   `X-Bgust-Tenant-ID`
    *   `X-Bgust-User-ID`

### 3. Orquestación Nativa con Docker
Permite la creación, inicio y destrucción de contenedores de tareas de manera programática mediante comunicación directa con la API del Docker Engine local (`/var/run/docker.sock`).

### 4. Write-Ahead Logging (WAL)
Simula un diario de transacciones (WAL) escribiendo eventos críticos de orquestación en el archivo local `ecosystem_wal.log` para auditoría y recuperación.

---

## 🚦 Endpoints de la API

| Endpoint | Método | Descripción | Destino / Acción |
| :--- | :---: | :--- | :--- |
| `/health` | `GET` | Estado de salud del Gateway | Retorna estado del microservicio |
| `/v1/jobs/containers` | `POST` | Crea e inicia un contenedor Docker | Orquestación interna |
| `/v1/jobs/containers/:id` | `DELETE` | Detiene y elimina un contenedor Docker | Orquestación interna |
| `/v1/flows/*` | `ANY` | Flujos de trabajo y ejecuciones | Proxied a `bgustflow` (5005) |
| `/v1/threads/*` | `ANY` | Hilos de conversación | Proxied a `bgustflow` (5005) |
| `/v1/models/*` | `ANY` | Gestión de modelos de IA | Proxied a `bgustserver` (8000) |
| `/v1/predict/*` | `ANY` | Inferencia de modelos | Proxied a `bgustserver` (8000) |

---

## 🛠️ Ejecución y Pruebas

`bgustforge` se encuentra integrado en el script central del ecosistema [forge-monitor.sh](file:///home/august/code/bgustecosystem/forge-monitor.sh).

### Construcción manual
```bash
cargo build -p bgustforge
```

### Ejecutar con el monitor del ecosistema
Desde la raíz del proyecto, ejecuta el script principal para arrancar todos los demonios (incluyendo `bgustforge`):
```bash
./forge-monitor.sh
```
Los logs del Gateway se guardarán automáticamente en `logs/bgustforge.log`.
