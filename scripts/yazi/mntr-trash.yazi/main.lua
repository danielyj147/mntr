local selected_or_hovered = ya.sync(function()
	local tab, paths = cx.active, {}
	for _, url in pairs(tab.selected) do
		paths[#paths + 1] = tostring(url)
	end
	if #paths == 0 and tab.current.hovered then
		paths[1] = tostring(tab.current.hovered.url)
	end
	return paths
end)

return {
	entry = function()
		ya.emit("escape", { visual = true })
		local paths = selected_or_hovered()
		if #paths == 0 then
			return
		end
		local output, err = Command("/usr/local/bin/mntr"):arg("trash"):arg(paths):output()
		if not output then
			ya.notify { title = "mntr trash", content = tostring(err), timeout = 6, level = "error" }
		elseif not output.status.success then
			ya.notify { title = "mntr trash", content = output.stderr ~= "" and output.stderr or output.stdout, timeout = 6, level = "error" }
		end
	end,
}
