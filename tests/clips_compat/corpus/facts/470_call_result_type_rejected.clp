(deftemplate item (slot n (type INTEGER)))
(defrule r => (assert (item (n (str-cat 1 2)))))
