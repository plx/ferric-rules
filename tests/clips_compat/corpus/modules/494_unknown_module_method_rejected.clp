;; A defmethod cannot name a module that does not exist.
;; Level: boundary
;; Covers: modules, defmethod, qualified-names, missing-module
(defmethod NOPE::f ((?x INTEGER)) ?x)
