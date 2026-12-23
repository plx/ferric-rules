(deftemplate item (slot n))
(defrule r (list $?x) => (assert (item (n (first$ ?x)))))
