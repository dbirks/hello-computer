# Source this file. It puts model settings in the environment without writing them to disk.
# Values already set win. Requires jq and a logged-in pi.
: "${PLANNER_BASE_URL:=$(jq -r '.providers.collective.baseUrl' "$HOME/.pi/agent/models.json")}"
: "${PLANNER_API_KEY:=$(pi auth print-api-key --provider collective)}"
: "${VALEN_BASE_URL:=$PLANNER_BASE_URL}"
: "${VALEN_API_KEY:=$PLANNER_API_KEY}"
export PLANNER_BASE_URL PLANNER_API_KEY VALEN_BASE_URL VALEN_API_KEY
