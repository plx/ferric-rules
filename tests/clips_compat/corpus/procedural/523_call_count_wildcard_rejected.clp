; A wildcard parameter leaves only a lower limit.
(deffunction v (?a $?b) ?b)
(defrule r => (v))
