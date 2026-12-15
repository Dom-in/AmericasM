-- Jobs and grades: seeded from ASXConfig.jobs into asx_jobs / asx_job_grades, served from memory.

ASXJobs = {}

local function gradeList(def)
    local out = {}
    for grade, g in pairs(def.grades or {}) do
        out[#out + 1] = {
            grade = grade,
            name = g.name,
            label = g.label,
            salary = g.salary or 0,
            is_boss = g.isBoss == true,
        }
    end
    table.sort(out, function(a, b)
        return a.grade < b.grade
    end)
    return out
end

--- Upserts every configured job and grade in one transaction. Rows for jobs no longer in the
--- config are kept, so characters that still hold such a job keep a valid reference.
function ASXJobs.seed()
    local steps = {}
    for name, def in pairs(ASXConfig.jobs) do
        steps[#steps + 1] = {
            query = "INSERT INTO asx_jobs (name, label, kind, whitelisted) VALUES (?, ?, ?, ?) ON DUPLICATE KEY UPDATE label = VALUES(label), kind = VALUES(kind), whitelisted = VALUES(whitelisted)",
            values = { name, def.label, def.kind or "civ", def.whitelisted and 1 or 0 },
        }
        for _, g in ipairs(gradeList(def)) do
            steps[#steps + 1] = {
                query = "INSERT INTO asx_job_grades (job_name, grade, name, label, salary, is_boss) VALUES (?, ?, ?, ?, ?, ?) ON DUPLICATE KEY UPDATE name = VALUES(name), label = VALUES(label), salary = VALUES(salary), is_boss = VALUES(is_boss)",
                values = { name, g.grade, g.name, g.label, g.salary, g.is_boss and 1 or 0 },
            }
        end
    end
    if not MySQL.transaction.await(steps) then
        error("seeding jobs failed", 0)
    end
end

--- Job table for a character, or nil if the job or grade does not exist.
function ASXJobs.resolve(name, grade, onduty)
    local def = ASXConfig.jobs[name]
    local g = def and def.grades and def.grades[grade]
    if g == nil then
        return nil
    end
    return {
        name = name,
        label = def.label,
        grade = grade,
        grade_name = g.name,
        grade_label = g.label,
        grade_salary = g.salary or 0,
        is_boss = g.isBoss == true,
        onduty = onduty == true,
    }
end

--- Plain list of every job with its grades.
function ASXJobs.all()
    local out = {}
    for name, def in pairs(ASXConfig.jobs) do
        out[name] = { name = name, label = def.label, kind = def.kind or "civ", whitelisted = def.whitelisted == true, grades = gradeList(def) }
    end
    return out
end
