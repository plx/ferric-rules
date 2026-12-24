(deftemplate task (slot while))
(defrule r (a ?x&:(loop-for-count (?i 1 2) do (assert (task (while 1))) (bind ?i 3))) =>)
