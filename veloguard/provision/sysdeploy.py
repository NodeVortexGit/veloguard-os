#!/usr/bin/env python3
"""A stub for updaters from before the guard was compiled: they run this file
out of the new release to deploy it. It hands the same arguments to that
release's `veloguard sysdeploy` (the staged one after --stage, else the
installed one for --rollback). Can go once nobody updates from 0.1.x.
"""
import os
import sys

args = sys.argv[1:]
root = args[args.index("--stage") + 1] if "--stage" in args[:-1] else "/"
guard = os.path.join(root, "opt/veloguard/bin/veloguard")
os.execv(guard, [guard, "sysdeploy", *args])
