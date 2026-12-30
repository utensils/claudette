/** Test definitions. The built-ins follow `src/workflow/catalog.rs`, with steps
 *  in the backend's sorted order. */

export const builtins = {
  planToPr: {
  "version": 1,
  "id": "plan-to-pr",
  "start": "plan",
  "steps": {
    "approve": {
      "type": "gate",
      "stage": "awaiting_approval",
      "on": {
        "approve": "open_pr",
        "request_changes": "incorporate"
      }
    },
    "approve_plan": {
      "type": "gate",
      "stage": "in_flight",
      "on": {
        "approve": "implement",
        "revise": "plan"
      }
    },
    "ask_rounds": {
      "type": "gate",
      "stage": "in_flight",
      "on": {
        "one_more": "incorporate",
        "accept": "approve",
        "stop": "stopped"
      }
    },
    "checks": {
      "type": "command",
      "run": [
        "make",
        "check"
      ],
      "on": {
        "passed": "review",
        "failed": "incorporate"
      },
      "needs_approval": false
    },
    "done": {
      "type": "end",
      "stage": "done"
    },
    "implement": {
      "type": "agents",
      "on": {
        "completed": "checks"
      },
      "use": [
        "implementer"
      ],
      "access": "write",
      "report": "worker"
    },
    "incorporate": {
      "type": "agents",
      "on": {
        "completed": "checks"
      },
      "use": [
        "implementer"
      ],
      "access": "write",
      "session": "implement",
      "max_rounds": 3,
      "exhausted": "ask_rounds"
    },
    "open_pr": {
      "type": "scm",
      "action": "create_pull_request",
      "on": {
        "created": "done"
      }
    },
    "plan": {
      "type": "agents",
      "on": {
        "ready": "approve_plan"
      },
      "use": [
        "planner"
      ],
      "report": "plan"
    },
    "review": {
      "type": "agents",
      "on": {
        "clean": "approve",
        "blocking": "incorporate"
      },
      "choose": "lua:review-router",
      "report": "findings"
    },
    "stopped": {
      "type": "end",
      "stage": "backlog"
    }
  }
},
  reviewAndFix: {
  "version": 1,
  "id": "review-and-fix",
  "start": "review",
  "steps": {
    "approve": {
      "type": "gate",
      "stage": "awaiting_approval",
      "on": {
        "approve": "done",
        "request_changes": "fix"
      }
    },
    "ask_rounds": {
      "type": "gate",
      "stage": "in_flight",
      "on": {
        "one_more": "fix",
        "accept": "approve",
        "stop": "stopped"
      }
    },
    "done": {
      "type": "end",
      "stage": "done"
    },
    "fix": {
      "type": "agents",
      "on": {
        "completed": "review"
      },
      "use": [
        "implementer"
      ],
      "access": "write",
      "report": "worker",
      "max_rounds": 2,
      "exhausted": "ask_rounds"
    },
    "review": {
      "type": "agents",
      "on": {
        "clean": "approve",
        "blocking": "fix"
      },
      "use": [
        "reviewer"
      ],
      "report": "findings"
    },
    "stopped": {
      "type": "end",
      "stage": "backlog"
    }
  }
},
  quickReview: {
  "version": 1,
  "id": "quick-review",
  "start": "review",
  "steps": {
    "done": {
      "type": "end",
      "stage": "done"
    },
    "review": {
      "type": "agents",
      "on": {
        "clean": "done",
        "blocking": "done"
      },
      "use": [
        "reviewer"
      ],
      "report": "findings"
    }
  }
},
};

export const twentySteps = {
  "start": "s1",
  "steps": {
    "end": {
      "type": "end",
      "stage": "done"
    },
    "halt": {
      "type": "end",
      "stage": "backlog"
    },
    "s1": {
      "type": "agents",
      "on": {
        "clean": "s2",
        "blocking": "ask_owner"
      },
      "report": "findings"
    },
    "s10": {
      "type": "command",
      "run": [
        "make",
        "check"
      ],
      "on": {
        "passed": "s11",
        "failed": "s9"
      }
    },
    "s11": {
      "type": "agents",
      "on": {
        "clean": "s12",
        "blocking": "s10"
      },
      "report": "findings"
    },
    "s12": {
      "type": "gate",
      "stage": "in_flight",
      "on": {
        "approve": "s13",
        "back": "s10",
        "stop": "halt"
      }
    },
    "s13": {
      "type": "agents",
      "on": {
        "clean": "s14",
        "blocking": "ask_owner"
      },
      "report": "findings"
    },
    "s14": {
      "type": "command",
      "run": [
        "make",
        "check"
      ],
      "on": {
        "passed": "s15",
        "failed": "s13"
      }
    },
    "s15": {
      "type": "agents",
      "on": {
        "clean": "s16",
        "blocking": "s14"
      },
      "report": "findings"
    },
    "s16": {
      "type": "gate",
      "stage": "in_flight",
      "on": {
        "approve": "s17",
        "back": "s14",
        "stop": "halt"
      }
    },
    "s17": {
      "type": "agents",
      "on": {
        "clean": "s18",
        "blocking": "ask_owner"
      },
      "report": "findings"
    },
    "s18": {
      "type": "command",
      "run": [
        "make",
        "check"
      ],
      "on": {
        "passed": "s19",
        "failed": "s17"
      }
    },
    "s19": {
      "type": "agents",
      "on": {
        "clean": "s20",
        "blocking": "s18"
      },
      "report": "findings"
    },
    "s2": {
      "type": "command",
      "run": [
        "make",
        "check"
      ],
      "on": {
        "passed": "s3",
        "failed": "s1"
      }
    },
    "s20": {
      "type": "gate",
      "stage": "in_flight",
      "on": {
        "approve": "end",
        "back": "s18",
        "stop": "halt"
      }
    },
    "s3": {
      "type": "agents",
      "on": {
        "clean": "s4",
        "blocking": "s2"
      },
      "report": "findings"
    },
    "s4": {
      "type": "gate",
      "stage": "in_flight",
      "on": {
        "approve": "s5",
        "back": "s2",
        "stop": "halt"
      }
    },
    "s5": {
      "type": "agents",
      "on": {
        "clean": "s6",
        "blocking": "ask_owner"
      },
      "report": "findings"
    },
    "s6": {
      "type": "command",
      "run": [
        "make",
        "check"
      ],
      "on": {
        "passed": "s7",
        "failed": "s5"
      }
    },
    "s7": {
      "type": "agents",
      "on": {
        "clean": "s8",
        "blocking": "s6"
      },
      "report": "findings"
    },
    "s8": {
      "type": "gate",
      "stage": "in_flight",
      "on": {
        "approve": "s9",
        "back": "s6",
        "stop": "halt"
      }
    },
    "s9": {
      "type": "agents",
      "on": {
        "clean": "s10",
        "blocking": "ask_owner"
      },
      "report": "findings"
    }
  }
};

export const loops = {
  "start": "plan",
  "steps": {
    "build": {
      "type": "agents",
      "on": {
        "completed": "unit"
      },
      "report": "worker",
      "access": "write"
    },
    "done": {
      "type": "end",
      "stage": "done"
    },
    "e2e": {
      "type": "command",
      "run": [
        "make",
        "check"
      ],
      "on": {
        "passed": "rev",
        "failed": "fixe"
      }
    },
    "fixe": {
      "type": "agents",
      "on": {
        "completed": "unit"
      },
      "report": "worker",
      "access": "write",
      "max_rounds": 3,
      "exhausted": "help"
    },
    "fixr": {
      "type": "agents",
      "on": {
        "completed": "unit"
      },
      "report": "worker",
      "access": "write",
      "max_rounds": 2,
      "exhausted": "help"
    },
    "fixu": {
      "type": "agents",
      "on": {
        "completed": "unit"
      },
      "report": "worker",
      "access": "write",
      "max_rounds": 3
    },
    "halt": {
      "type": "end",
      "stage": "backlog"
    },
    "help": {
      "type": "gate",
      "stage": "in_flight",
      "on": {
        "again": "fixe",
        "restart": "plan",
        "ok": "ship",
        "stop": "halt"
      }
    },
    "ok": {
      "type": "gate",
      "stage": "in_flight",
      "on": {
        "approve": "build",
        "revise": "plan"
      }
    },
    "plan": {
      "type": "agents",
      "on": {
        "ready": "ok"
      },
      "report": "plan"
    },
    "rev": {
      "type": "agents",
      "on": {
        "clean": "ship",
        "blocking": "fixr"
      },
      "report": "findings"
    },
    "ship": {
      "type": "gate",
      "stage": "in_flight",
      "on": {
        "approve": "done",
        "no": "fixr"
      }
    },
    "unit": {
      "type": "command",
      "run": [
        "make",
        "check"
      ],
      "on": {
        "passed": "e2e",
        "failed": "fixu"
      }
    }
  }
};
