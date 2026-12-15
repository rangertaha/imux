-- Move between Neovim's windows and imux's panes with the same keys.
--
-- Each key moves to the window that way; at Neovim's edge, where there is
-- none, it asks imux to move to the pane that way (`imux run focus left`).
-- imux gives Neovim the keys while it runs:
--
--   passthrough nvim $mod+h $mod+j $mod+k $mod+l
--
-- The keys are Alt+h/j/k/l, imux's default $mod. Others:
--
--   vim.g.imux_navigator_keys = { h = "<C-h>", j = "<C-j>", k = "<C-k>", l = "<C-l>" }
--
-- Set vim.g.imux_navigator_keys = false for no mappings, and map
-- `:ImuxNavigate h` (j, k, l) yourself.

if vim.g.loaded_imux_navigator then
  return
end
vim.g.loaded_imux_navigator = true

local towards = { h = "left", j = "down", k = "up", l = "right" }

local function navigate(way)
  local from = vim.api.nvim_get_current_win()
  vim.cmd("wincmd " .. way)
  if vim.api.nvim_get_current_win() ~= from or vim.env.IMUX == nil then
    return
  end
  -- Not waited for: Neovim never held up by imux. Not on the PATH (an
  -- nvim started with another one): nothing, not an error on each key.
  local imux = vim.env.IMUX_BIN or "imux"
  if vim.fn.executable(imux) ~= 1 then
    return
  end
  pcall(vim.fn.jobstart, { imux, "run", "focus", towards[way] }, { detach = true })
end

vim.api.nvim_create_user_command("ImuxNavigate", function(command)
  local way = command.args
  if towards[way] == nil then
    vim.notify("ImuxNavigate: h, j, k or l", vim.log.levels.ERROR)
    return
  end
  navigate(way)
end, { nargs = 1 })

local keys = vim.g.imux_navigator_keys
if keys == false then
  return
end
keys = keys or { h = "<M-h>", j = "<M-j>", k = "<M-k>", l = "<M-l>" }
for way, key in pairs(keys) do
  if towards[way] ~= nil then
    -- Insert and visual mode too: imux gives Neovim the keys in every
    -- mode, and an Alt key not mapped there leaves insert mode.
    vim.keymap.set({ "n", "i", "x" }, key, function()
      navigate(way)
    end, { silent = true, desc = "imux: window or pane " .. towards[way] })
  end
end
