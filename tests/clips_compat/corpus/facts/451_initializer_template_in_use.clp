(deftemplate item (slot v))
(defglobal ?*n* = (length$ (find-all-facts ((?i item)) TRUE)))
(deftemplate item (slot v) (slot w))
