; Neither rule fires, and CLIPS does not look into create$ when it loads them.
(deftemplate item (multislot tags (allowed-symbols a) (cardinality 0 1)))
(defrule wrong-value (never) => (assert (item (tags (create$ z)))))
(defrule too-many (never) => (assert (item (tags (create$ a a)))))
(defrule marker => (printout t loaded crlf))
