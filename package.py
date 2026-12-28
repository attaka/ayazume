"""Archive the committed source and vendored library."""
from pathlib import Path
import subprocess
root = Path(__file__).resolve().parent
subprocess.run(["git","archive","--format=zip","--prefix=ayazume/",
                "-o",str(root.parent/"ayazume.zip"),"HEAD"],cwd=root,check=True)
